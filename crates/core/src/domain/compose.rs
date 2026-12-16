//! The composer: from a session's arc and the voice's timeline to a [`Score`]
//!.
//!
//! The key and a gentle mode come from the seed. The progression is a search:
//! the session is cut into slots of 8 to 20 s (longer when deeper, `C13`),
//! grouped in phrases that leave home and come back (`C28`, see
//! [`phrase`](super::phrase)), and a beam search keeps the chord sequences
//! that play each phrase's functions with the tension (see [`TensionModel`])
//! closest to the arc's target, the closest voice leading, a top voice that
//! moves by step, never a dominant resolving onto the tonic (`C15`), nothing
//! heard again too soon, and a small seeded preference so that two seeds give
//! two progressions. A drone holds
//! the tonic and its fifth underneath; the beat glides at most 0.9 Hz a minute
//! between the practice's bands.

use serde::{Deserialize, Serialize};

use super::arc::{Arc, Phase};
use std::collections::HashMap;

use super::harmony::{
    Chord, FURTHEST_LEAD, Register, TensionModel, is_strong_cadence, nearest, voice_leading,
    voicings,
};
use super::phrase::{Function, PHRASE_LEN, plan};
use super::pitch::{Key, Midi, Mode, hz, pitch_class};
use super::random::Rng;
use super::score::{Beat, BeatPoint, ChordEvent, Listening, Score, ScoreError, Span};

/// What the session is for: it sets the beat's band, the fades and the mood.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Practice {
    /// Hypnosis: alpha settling into theta (about 10 → 6 Hz), back on return.
    Hypnosis,
    /// Meditation: relaxed wakefulness, alpha (about 10 → 8 Hz).
    Meditation,
    /// Sleep: alpha down to delta (about 9 → 3 Hz), no return, a long fade.
    Sleep,
    /// Cardiac coherence: awake and calm, alpha (about 10 → 9
    /// Hz), the swell pacing the breath at 4/6 from the induction to the
    /// end of the work.
    Coherence,
    /// A sound to work by: one section, a steady and moderate
    /// tension, clear modes, no beat in the score (the focus sound adds its
    /// own, on headphones only). Not a guided session: left out of
    /// [`Practice::ALL`].
    Focus,
}

/// The breath the music paces in a cardiac coherence, seconds: in 4, out 6,
/// six a minute. The swell rises over 40 % of its period.
pub const COHERENCE_BREATH_S: f64 = 10.0;

impl Practice {
    /// Every practice.
    pub const ALL: [Self; 4] = [
        Self::Hypnosis,
        Self::Meditation,
        Self::Sleep,
        Self::Coherence,
    ];

    /// The beat's frequency at the start (and back on return) and at the
    /// floor, Hz.
    pub fn beat_band(self) -> (f64, f64) {
        match self {
            Practice::Hypnosis => (10.0, 6.0),
            Practice::Meditation => (10.0, 8.0),
            Practice::Sleep => (9.0, 3.0),
            Practice::Coherence => (10.0, 9.0),
            Practice::Focus => (14.0, 14.0),
        }
    }

    /// The modes it draws from, with their weights.
    fn modes(self) -> &'static [(Mode, f64)] {
        match self {
            Practice::Hypnosis => &[
                (Mode::Lydian, 3.0),
                (Mode::Ionian, 2.0),
                (Mode::MajorPentatonic, 2.0),
                (Mode::Dorian, 2.0),
                (Mode::Mixolydian, 1.0),
            ],
            Practice::Meditation => &[
                (Mode::Dorian, 3.0),
                (Mode::Ionian, 2.0),
                (Mode::Lydian, 2.0),
                (Mode::MajorPentatonic, 2.0),
                (Mode::MinorPentatonic, 1.0),
            ],
            Practice::Coherence => &[
                (Mode::Ionian, 3.0),
                (Mode::Lydian, 2.0),
                (Mode::MajorPentatonic, 2.0),
                (Mode::Dorian, 1.0),
            ],
            Practice::Focus => &[
                (Mode::Ionian, 3.0),
                (Mode::Lydian, 2.0),
                (Mode::MajorPentatonic, 2.0),
                (Mode::Mixolydian, 1.0),
            ],
            Practice::Sleep => &[
                (Mode::MajorPentatonic, 3.0),
                (Mode::Ionian, 2.0),
                (Mode::Lydian, 2.0),
                (Mode::Aeolian, 1.0),
            ],
        }
    }
}

/// What the composer needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Every random choice comes from it.
    pub seed: u64,
    /// Headphones or speaker (S5).
    pub listening: Listening,
    /// Hypnosis, meditation, sleep or cardiac coherence.
    pub practice: Practice,
    /// The session's phases and tension targets.
    pub arc: Arc,
    /// Where the voice speaks, seconds.
    pub speech: Vec<Span>,
    /// A mode to use instead of drawing one.
    pub mode: Option<Mode>,
}

/// Shortest and longest chord, seconds (`C13`).
pub const CHORD_SECONDS: (f64, f64) = (8.0, 20.0);

/// The beat's glide, Hz per minute: under the 1 Hz of S2, with a margin.
const GLIDE_HZ_PER_MIN: f64 = 0.9;

/// How far from the target tension a chord may stand at no cost.
const TENSION_BAND: f64 = 0.04;

/// Paths the progression's search keeps at each step.
const BEAM: usize = 24;

/// Writes the score for a request. Fails only if the arc is invalid; the
/// result always passes [`Score::validate`].
pub fn compose(request: &Request) -> Result<Score, ScoreError> {
    request.arc.validate()?;
    let seed = request.seed;
    let key = choose_key(seed, request.practice, request.mode);
    let drone = drone(key);
    let register = Register::above(&drone);
    let model = TensionModel::new(key, &drone, register);
    let slots = slots(seed, &request.arc);
    let chords = progression(seed, &model, &request.arc, &slots);
    let beat = beat(request.practice, request.listening, &request.arc, key);
    let total = request.arc.seconds();
    // Heard over `dsp::FADE_HEARD_SHARE` of their length (`C26`: at least 8 s in,
    // 15 s out, 60 s out for sleep), with a margin for the swell.
    let (mut fade_in, mut fade_out): (f64, f64) = match request.practice {
        Practice::Sleep => (12.0, 80.0),
        _ => (12.0, 22.0),
    };
    // A short session shortens them: ramps over more than a fifth of it
    // would widen its loudness range past `C25` (8 LU).
    let room = 0.2 * total;
    if fade_in + fade_out > room {
        let k = room / (fade_in + fade_out);
        fade_in *= k;
        fade_out *= k;
    }
    let score = Score {
        seed,
        listening: request.listening,
        key,
        arc: request.arc.clone(),
        chords,
        drone,
        beat,
        swell_seconds: match request.practice {
            Practice::Sleep => 11.0,
            Practice::Coherence => COHERENCE_BREATH_S,
            _ => 10.0,
        },
        speech: request.speech.clone(),
        fade_in,
        fade_out,
        pacer: (request.practice == Practice::Coherence)
            .then(|| pacer(&request.arc))
            .flatten(),
    };
    score.validate()?;
    Ok(score)
}

/// Where a cardiac coherence paces the breath: from the induction to the end
/// of the work.
fn pacer(arc: &Arc) -> Option<Span> {
    let paced: Vec<_> = arc
        .sections
        .iter()
        .filter(|s| matches!(s.phase, Phase::Induction | Phase::Work))
        .collect();
    match (paced.first(), paced.last()) {
        (Some(a), Some(b)) if b.end > a.start => Some(Span {
            start: a.start,
            end: b.end,
        }),
        _ => None,
    }
}

/// The tension of each chord of a score, as the composer measured it.
pub fn progression_tension(score: &Score) -> Vec<f64> {
    let model = TensionModel::new(score.key, &score.drone, Register::above(&score.drone));
    let mut previous: Option<Chord> = None;
    score
        .chords
        .iter()
        .map(|c| {
            let chord = Chord {
                root: c.root,
                quality: c.quality,
            };
            let t = model.tension(previous, chord, &c.notes);
            previous = Some(chord);
            t
        })
        .collect()
}

/// A tonic whose drone sits between C2 and G2 (65–98 Hz: warm, not muddy),
/// and a gentle mode.
pub(crate) fn choose_key(seed: u64, practice: Practice, mode: Option<Mode>) -> Key {
    let mut rng = Rng::stream(seed, "key");
    // C, D, Eb, E, F, G, with Ab and A lower down.
    const TONICS: [(u8, f64); 8] = [
        (0, 2.0),
        (2, 3.0),
        (3, 2.0),
        (4, 2.0),
        (5, 2.0),
        (7, 2.0),
        (8, 1.0),
        (9, 2.0),
    ];
    let weights: Vec<f64> = TONICS.iter().map(|(_, w)| *w).collect();
    let tonic = TONICS[rng.weighted(&weights)].0;
    let mode = mode.unwrap_or_else(|| {
        let modes = practice.modes();
        let weights: Vec<f64> = modes.iter().map(|(_, w)| *w).collect();
        modes[rng.weighted(&weights)].0
    });
    Key { tonic, mode }
}

/// The tonic between C2 (36) and G2 (43) — or the octave below for Ab and A —
/// and its fifth.
pub(crate) fn drone(key: Key) -> Vec<Midi> {
    let mut tonic = 36 + key.tonic % 12;
    if tonic > 43 {
        tonic -= 12;
    }
    vec![tonic, tonic + 7]
}

/// How deep the arc is at `t`: 0 at the lightest target (0.35), 1 at the
/// floor (0.1).
fn depth(arc: &Arc, t: f64) -> f64 {
    ((0.35 - arc.tension_at(t)) / 0.25).clamp(0.0, 1.0)
}

/// Chord slots, back to back over the arc: 9 s when light, up to 18 s at the
/// floor, a little jitter, every one within 8–20 s (the last one too, unless
/// the session is shorter than 8 s).
fn slots(seed: u64, arc: &Arc) -> Vec<(f64, f64)> {
    let mut rng = Rng::stream(seed, "slots");
    let total = arc.seconds();
    let (shortest, longest) = CHORD_SECONDS;
    let mut slots = Vec::new();
    let mut at = 0.0;
    while total - at > longest {
        let wanted = 9.0 + 9.0 * depth(arc, at) + rng.range(-1.5, 1.5);
        let seconds = wanted.clamp(shortest, longest.min(total - at - shortest));
        slots.push((at, seconds));
        at += seconds;
    }
    slots.push((at, total - at));
    slots
}

/// Voicings already led: from a previous voicing to a chord of the
/// vocabulary.
type Leads = HashMap<(Option<Vec<Midi>>, usize), Vec<Vec<Midi>>>;

/// One node of the search: a chord, its voicing, and where it came from.
struct Node {
    chord: Chord,
    notes: Vec<Midi>,
    parent: Option<usize>,
}

/// A path the search keeps.
#[derive(Clone)]
struct Path {
    cost: f64,
    node: usize,
    /// The chords so far, the latest first, up to [`MEMORY`].
    recent: Vec<Chord>,
    /// The last chord's roughness, on the model's scale.
    rough: f64,
}

/// The arc's tension where the composer asks for its smoothest chords,
/// nearest home.
const ROUGH_FLOOR_TENSION: f64 = 0.1;
/// The arc's tension above `ROUGH_FLOOR_TENSION` that asks for the
/// vocabulary's roughest chords, farthest from home.
const ROUGH_SPAN_TENSION: f64 = 0.25;
/// How far a chord's roughness (or distance from home) may sit from the
/// arc's before it costs.
const ROUGH_BAND: f64 = 0.15;
/// The weight of a chord's roughness missing the arc's (`C18`): the music
/// carries the arc in its texture, not only in its harmony.
const ROUGH_FOLLOW: f64 = 1.5;
/// The weight of a chord's distance from the key's centre missing the
/// arc's (`C18`): each dimension of the tension follows the arc, not only
/// their sum.
const TONAL_FOLLOW: f64 = 3.0;
/// The weight of a rougher chord than the last during the induction (`C17`).
const ROUGH_RISE: f64 = 20.0;

/// Among the voicings near the lead (a few semitones more motion at most),
/// the smoothest over the drone.
fn smooth_lead(
    model: &TensionModel,
    previous: Option<&[Midi]>,
    led: &[Midi],
    voicings: &[Vec<Midi>],
) -> Option<Vec<Midi>> {
    let reach = previous.map_or(f64::INFINITY, |p| voice_leading(p, led) + 4.0);
    voicings
        .iter()
        .filter(|v| previous.is_none_or(|p| voice_leading(p, v) <= reach))
        .min_by(|a, b| model.roughness(a).total_cmp(&model.roughness(b)))
        .cloned()
}

/// The progression: a beam search over the slots, from home to home.
fn progression(
    seed: u64,
    model: &TensionModel,
    arc: &Arc,
    slots: &[(f64, f64)],
) -> Vec<ChordEvent> {
    let mut rng = Rng::stream(seed, "progression");
    progression_from(&mut rng, model, arc, slots, None, true)
}

/// The seeded taste for some chords over others, renewed every step.
const TASTE: f64 = 0.06;
/// How many chords back the search remembers: two phrases.
const MEMORY: usize = 2 * PHRASE_LEN;
/// What the same chord costs again, over how many chords ago it was heard.
const SAME_CHORD: f64 = 0.3;
/// What another chord on the same root costs, likewise (home excepted: it
/// is meant to come back).
const SAME_ROOT: f64 = 0.12;
/// What two colours of one chord cost when the first is no suspension.
const UNRESOLVED: f64 = 0.15;
/// What a chord costs when it is not of the function its phrase asks
/// (`C28`): enough to draw the phrase, too little to pull the harmony off
/// the arc (`C18`).
const OFF_ROLE: f64 = 0.15;
/// Chords within which three roots are heard, when the search can (`C28`).
const FEW_ROOTS_OVER: usize = 6;
/// How many of the closest voicings of a chord the search weighs.
const NEAR_VOICINGS: usize = 3;

/// What the top voice costs, as a melody: steps are free, holding a note or
/// a third costs a little, a leap more.
fn melody(from: &[Midi], to: &[Midi]) -> f64 {
    match (from.last(), to.last()) {
        (Some(a), Some(b)) => match a.abs_diff(*b) {
            0 => 0.03,
            1 | 2 => 0.0,
            3 | 4 => 0.03,
            leap => 0.03 * f64::from(leap - 2),
        },
        _ => 0.0,
    }
}

/// Where a progression goes on from: the last chord played, its voicing, and
/// those before it (the composer writes phrase after phrase).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Played {
    pub chord: Chord,
    pub notes: Vec<Midi>,
    /// The chords before it, the latest first, up to [`MEMORY`].
    pub earlier: Vec<Chord>,
}

impl Played {
    /// What was played once `chord` follows `previous`.
    pub fn after(previous: Option<Self>, chord: Chord, notes: Vec<Midi>) -> Self {
        Self {
            chord,
            notes,
            earlier: previous.map_or_else(Vec::new, |p| remember(p.chord, &p.earlier)),
        }
    }
}

/// `last` put before `earlier`, as far back as [`MEMORY`].
fn remember(last: Chord, earlier: &[Chord]) -> Vec<Chord> {
    std::iter::once(last)
        .chain(earlier.iter().copied())
        .take(MEMORY)
        .collect()
}

/// The progression over `slots`, after `from` (or from home when `None`),
/// ending at home when `home_last`. Draws its taste from `rng`, which a
/// phrase hands on to the next.
pub(crate) fn progression_from(
    rng: &mut Rng,
    model: &TensionModel,
    arc: &Arc,
    slots: &[(f64, f64)],
    from: Option<&Played>,
    home_last: bool,
) -> Vec<ChordEvent> {
    let key = model.key();
    let register = model.register();
    let vocabulary = model.vocabulary();
    let voiced: Vec<Vec<Vec<Midi>>> = vocabulary.iter().map(|c| voicings(*c, register)).collect();
    let mut leads: Leads = HashMap::new();
    let mut nodes: Vec<Node> = Vec::new();
    let start = match from {
        None => Path {
            cost: 0.0,
            node: usize::MAX,
            recent: Vec::new(),
            rough: f64::INFINITY,
        },
        Some(played) => {
            nodes.push(Node {
                chord: played.chord,
                notes: played.notes.clone(),
                parent: None,
            });
            Path {
                cost: 0.0,
                node: 0,
                recent: remember(played.chord, &played.earlier),
                rough: model.rough_level(&played.notes),
            }
        }
    };
    let middle = |step: usize| slots[step].0 + 0.5 * slots[step].1;
    let roles = plan(
        rng,
        slots.len(),
        |step| depth(arc, middle(step)),
        from.map(|played| Function::of(key, played.chord)),
        home_last,
    );
    let mut beam: Vec<Path> = vec![start];
    let mut targets = Vec::with_capacity(slots.len());
    for (step, (start, seconds)) in slots.iter().enumerate() {
        // The arc's tension, and the phrase's wave on it: smaller when deep.
        let role = roles[step];
        let wave = role.lift() * (1.0 - 0.4 * depth(arc, middle(step)));
        let target = (arc.tension_at(middle(step)) + wave).max(0.04);
        targets.push(target);
        // Where the arc stands between its deepest and its lightest: the
        // roughness and the distance from home it asks for, each on the
        // vocabulary's scale (C18).
        let arc_level = ((target - ROUGH_FLOOR_TENSION) / ROUGH_SPAN_TENSION).clamp(0.0, 1.0);
        // The induction only settles: never a rougher chord than the last (C17).
        let settling = arc
            .section_at(start + 0.5 * seconds)
            .is_some_and(|s| s.phase == Phase::Induction);
        // A seeded taste for some chords over others, renewed every step.
        let taste: Vec<f64> = vocabulary.iter().map(|_| TASTE * rng.unit()).collect();
        // Another chord than the last: the harmony moves at every chord, to
        // another root or, on the same one, to another colour. The function
        // the phrase asks is a cost, not a rule, so that the arc keeps the
        // last word over minutes (`C18`, `C19`).
        // A root lasts two chords at most, and home comes back when the phrase
        // asks for it (the session starts and ends there, `C28`): those stay
        // rules; the other functions are a cost (`OFF_ROLE`).
        let fits = |recent: &[Chord], chord: Chord, strict: bool| {
            let moves = recent.first().is_none_or(|p| {
                !is_strong_cadence(key, *p, chord)
                    && (p.root != chord.root
                        || (role == Function::Home
                            && *p != chord
                            && recent.get(1).is_none_or(|b| b.root != chord.root)))
            });
            let home = Function::of(key, chord) == Function::Home;
            // Two roots going back and forth are no progression: away from
            // home, a third comes within a few chords (three in three
            // minutes).
            let roots: std::collections::BTreeSet<u8> = recent
                .iter()
                .take(FEW_ROOTS_OVER - 1)
                .map(|c| c.root)
                .chain([chord.root])
                .collect();
            let varied = recent.len() + 1 < FEW_ROOTS_OVER || roots.len() >= 3;
            // Home is where the phrase asks for it, and only there.
            moves
                && (!strict
                    || if role == Function::Home {
                        home
                    } else {
                        !home && varied
                    })
        };
        let mut next: Vec<Path> = Vec::new();
        // Should no path have such a chord within reach, any other root
        // will do, then any voicing.
        for (strict, furthest) in [
            (true, FURTHEST_LEAD),
            (true, f64::INFINITY),
            (false, FURTHEST_LEAD),
            (false, f64::INFINITY),
        ] {
            if !next.is_empty() {
                break;
            }
            for path in &beam {
                let previous_notes =
                    (path.node != usize::MAX).then(|| nodes[path.node].notes.clone());
                let previous = path.recent.first().copied();
                for (c, chord) in vocabulary.iter().enumerate() {
                    if !fits(&path.recent, *chord, strict) {
                        continue;
                    }
                    let near = leads
                        .entry((previous_notes.clone(), c))
                        .or_insert_with(|| {
                            nearest(
                                previous_notes.as_deref(),
                                &voiced[c],
                                register,
                                NEAR_VOICINGS,
                            )
                        })
                        .clone();
                    let Some(led) = near.first() else {
                        continue;
                    };
                    // While settling, the smoothest voicing close to the lead is
                    // a candidate too.
                    let smooth = settling
                        .then(|| {
                            smooth_lead(model, previous_notes.as_deref(), led, &voiced[c])
                                .filter(|v| !near.contains(v))
                        })
                        .flatten();
                    for notes in near.iter().cloned().chain(smooth) {
                        // Two names for the same notes are no change (Gsus4 and
                        // Csus2), and voices do not leap together.
                        if previous_notes
                            .as_deref()
                            .is_some_and(|p| p == notes || voice_leading(p, &notes) > furthest)
                        {
                            continue;
                        }
                        let tension = model.tension(previous, *chord, &notes);
                        let rough = model.rough_level(&notes);
                        // Within a small band around the target, colour and variety
                        // decide; beyond it, the distance does.
                        let miss = ((tension - target).abs() - TENSION_BAND).max(0.0);
                        let mut cost = path.cost + 10.0 * miss.powi(2) + taste[c];
                        if Function::of(key, *chord) != role {
                            cost += OFF_ROLE;
                        }
                        let rough_miss = ((rough - arc_level).abs() - ROUGH_BAND).max(0.0);
                        cost += ROUGH_FOLLOW * rough_miss.powi(2);
                        let tonal_miss =
                            ((model.tonal_level(*chord) - arc_level).abs() - ROUGH_BAND).max(0.0);
                        cost += TONAL_FOLLOW * tonal_miss.powi(2);
                        if settling {
                            cost += ROUGH_RISE * (rough - path.rough).max(0.0).powi(2);
                        }
                        if let Some(p) = &previous_notes {
                            cost += 0.004 * voice_leading(p, &notes) + melody(p, &notes);
                        }
                        // A suspension resolves; a resolved chord seldom tenses
                        // up again on the spot.
                        if previous
                            .is_some_and(|p| p.root == chord.root && !p.quality.is_suspended())
                        {
                            cost += UNRESOLVED;
                        }
                        // Variety: the sooner a chord comes back, the dearer.
                        for (ago, heard) in path.recent.iter().enumerate().skip(1) {
                            if heard == chord {
                                cost += SAME_CHORD / ago as f64;
                            } else if heard.root == chord.root && role != Function::Home {
                                cost += SAME_ROOT / ago as f64;
                            }
                        }
                        nodes.push(Node {
                            chord: *chord,
                            notes,
                            parent: (path.node != usize::MAX).then_some(path.node),
                        });
                        next.push(Path {
                            cost,
                            node: nodes.len() - 1,
                            recent: remember(*chord, &path.recent),
                            rough,
                        });
                    }
                }
            }
        }
        next.sort_by(|a, b| a.cost.total_cmp(&b.cost).then(a.node.cmp(&b.node)));
        // Keep the best path per (chord, voicing) so the beam stays varied.
        let mut kept: Vec<Path> = Vec::with_capacity(BEAM);
        for p in next {
            let n = &nodes[p.node];
            if kept
                .iter()
                .any(|k| nodes[k.node].chord == n.chord && nodes[k.node].notes == n.notes)
            {
                continue;
            }
            kept.push(p);
            if kept.len() == BEAM {
                break;
            }
        }
        if kept.is_empty() {
            break;
        }
        beam = kept;
    }
    // Walk the best path back.
    let mut chain = Vec::with_capacity(slots.len());
    let mut at = beam.first().map(|p| p.node);
    while let Some(i) = at {
        chain.push(i);
        at = nodes[i].parent;
    }
    chain.reverse();
    if from.is_some() {
        // The chord it went on from was played already.
        chain.remove(0);
    }
    chain
        .iter()
        .zip(slots)
        .zip(targets)
        .map(|((i, (start, seconds)), target)| {
            let node = &nodes[*i];
            ChordEvent {
                start: *start,
                seconds: *seconds,
                root: node.chord.root,
                quality: node.chord.quality,
                notes: node.notes.clone(),
                target_tension: target,
            }
        })
        .collect()
}

/// The beat texture: binaural on headphones, monaural or isochronic on a
/// speaker (S5), on a carrier in the key between 150 and 300 Hz, its
/// frequency gliding between the practice's bands.
fn beat(practice: Practice, listening: Listening, arc: &Arc, key: Key) -> Beat {
    let carrier_hz = carrier(key);
    let points = beat_points(practice, arc);
    match (listening, practice) {
        (_, Practice::Focus) => Beat::None,
        (Listening::Headphones, _) => Beat::Binaural {
            carrier_hz,
            points,
            level_db: -15.0,
        },
        (Listening::Speaker, Practice::Sleep) => Beat::Isochronic {
            carrier_hz,
            points,
            level_db: -18.0,
        },
        (Listening::Speaker, _) => Beat::Monaural {
            carrier_hz,
            points,
            level_db: -15.0,
        },
    }
}

/// The tonic or the fifth, in the octave between 150 and 300 Hz, whichever is
/// closer to 200 Hz (`C5`): a pitch the key always holds. The drone and the
/// pads sound it too; the synthesiser leaves a hole in the music around it,
/// so that steady music there neither fills in a monaural or isochronic
/// envelope (`C10`) nor pulls a binaural ear's tone off its frequency (`C6`).
fn carrier(key: Key) -> f64 {
    let mut best = 200.0;
    let mut best_gap = f64::INFINITY;
    for pc in [key.tonic % 12, (key.tonic + 7) % 12] {
        for note in 40u8..80 {
            let f = hz(note);
            if pitch_class(note) == pc && (150.0..=300.0).contains(&f) {
                let gap = (f / 200.0).log2().abs();
                if gap < best_gap {
                    best_gap = gap;
                    best = f;
                }
            }
        }
    }
    best
}

/// The beat's curve: the start band on arrival, down to the floor through
/// induction and deepening, held through the work, back up on return; never
/// faster than [`GLIDE_HZ_PER_MIN`].
fn beat_points(practice: Practice, arc: &Arc) -> Vec<BeatPoint> {
    let (top, floor) = practice.beat_band();
    let descent: Vec<_> = arc
        .sections
        .iter()
        .filter(|s| matches!(s.phase, Phase::Induction | Phase::Deepening))
        .collect();
    let (d0, d1) = match (descent.first(), descent.last()) {
        (Some(a), Some(b)) => (a.start, b.end),
        _ => (0.0, arc.seconds()),
    };
    let wanted = |t: f64| -> f64 {
        match arc.section_at(t).map(|s| (s.phase, s.start, s.end)) {
            Some((Phase::Arrival, ..)) => top,
            Some((Phase::Induction | Phase::Deepening, ..)) => {
                let x = ((t - d0) / (d1 - d0).max(1e-9)).clamp(0.0, 1.0);
                top + (floor - top) * x
            }
            Some((Phase::Return, start, end)) => {
                let x = ((t - start) / (end - start).max(1e-9)).clamp(0.0, 1.0);
                floor + (top - floor) * x
            }
            _ => floor,
        }
    };
    const STEP: f64 = 10.0;
    let max_step = GLIDE_HZ_PER_MIN * STEP / 60.0;
    let total = arc.seconds();
    let mut points = vec![BeatPoint { at: 0.0, hz: top }];
    let mut hz = top;
    let mut t = 0.0;
    while t < total {
        let next = (t + STEP).min(total);
        let limit = max_step * (next - t) / STEP;
        hz += (wanted(next) - hz).clamp(-limit, limit);
        points.push(BeatPoint { at: next, hz });
        t = next;
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dsp::FADE_HEARD_SHARE;
    use crate::domain::pitch::Quality;
    use crate::domain::score::MAX_GLIDE_HZ_PER_MIN;

    fn hypnosis_arc(seconds: f64) -> Arc {
        Arc::standard(
            seconds,
            &[
                (Phase::Arrival, 0.08),
                (Phase::Induction, 0.17),
                (Phase::Deepening, 0.17),
                (Phase::Work, 0.38),
                (Phase::Anchor, 0.1),
                (Phase::Return, 0.1),
            ],
        )
        .expect("arc")
    }

    fn arc_for(practice: Practice, seconds: f64) -> Arc {
        match practice {
            Practice::Hypnosis => hypnosis_arc(seconds),
            Practice::Meditation => Arc::standard(
                seconds,
                &[
                    (Phase::Arrival, 0.1),
                    (Phase::Induction, 0.2),
                    (Phase::Work, 0.6),
                    (Phase::Return, 0.1),
                ],
            )
            .expect("arc"),
            Practice::Coherence => Arc::standard(
                seconds,
                &[
                    (Phase::Arrival, 0.1),
                    (Phase::Induction, 0.15),
                    (Phase::Work, 0.65),
                    (Phase::Return, 0.1),
                ],
            )
            .expect("arc"),
            Practice::Sleep => Arc::standard(
                seconds,
                &[
                    (Phase::Arrival, 0.1),
                    (Phase::Induction, 0.2),
                    (Phase::Deepening, 0.2),
                    (Phase::Work, 0.5),
                ],
            )
            .expect("arc"),
            Practice::Focus => crate::domain::focus::arc(seconds),
        }
    }

    fn request(seed: u64, practice: Practice, listening: Listening, seconds: f64) -> Request {
        Request {
            seed,
            listening,
            practice,
            arc: arc_for(practice, seconds),
            speech: vec![Span {
                start: 12.0,
                end: 20.0,
            }],
            mode: None,
        }
    }

    #[test]
    fn a_coherence_paces_the_breath_from_the_induction_to_the_end_of_the_work() {
        // in 4 s, out 6 s; the other practices are not paced.
        let arc = arc_for(Practice::Coherence, 600.0);
        let score = compose(&request(
            3,
            Practice::Coherence,
            Listening::Headphones,
            600.0,
        ))
        .expect("score");
        let induction = arc.sections.iter().find(|s| s.phase == Phase::Induction);
        let work = arc.sections.iter().find(|s| s.phase == Phase::Work);
        let (Some(induction), Some(work), Some(pacer)) = (induction, work, score.pacer) else {
            panic!("a pacer from the induction to the work: {:?}", score.pacer);
        };
        assert!((pacer.start - induction.start).abs() < 1e-9);
        assert!((pacer.end - work.end).abs() < 1e-9);
        assert!((score.swell_seconds - COHERENCE_BREATH_S).abs() < 1e-9);
        for practice in [Practice::Hypnosis, Practice::Meditation, Practice::Sleep] {
            let other =
                compose(&request(3, practice, Listening::Headphones, 600.0)).expect("score");
            assert_eq!(other.pacer, None, "{practice:?}");
        }
    }

    #[test]
    fn every_practice_and_listening_composes_a_valid_score() {
        for practice in Practice::ALL {
            for listening in [Listening::Headphones, Listening::Speaker] {
                for seed in 0..3 {
                    let score =
                        compose(&request(seed, practice, listening, 600.0)).expect("composes");
                    assert_eq!(score.validate(), Ok(()));
                    match (&score.beat, listening) {
                        (Beat::Binaural { .. }, Listening::Headphones) => {}
                        (Beat::Monaural { .. } | Beat::Isochronic { .. }, Listening::Speaker) => {}
                        (beat, _) => panic!("S5: {beat:?} for {listening:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn c13_chords_last_8_to_20_seconds() {
        for seconds in [45.0, 300.0, 1_237.0, 2_700.0] {
            let score = compose(&request(
                3,
                Practice::Hypnosis,
                Listening::Headphones,
                seconds,
            ))
            .expect("composes");
            for c in &score.chords {
                assert!(
                    (CHORD_SECONDS.0 - 1e-9..=CHORD_SECONDS.1 + 1e-9).contains(&c.seconds),
                    "{seconds}: {} s",
                    c.seconds
                );
            }
            // Slower when deeper: work chords are longer than arrival chords.
            let mean = |phase: Phase| {
                let in_phase: Vec<f64> = score
                    .chords
                    .iter()
                    .filter(|c| score.arc.section_at(c.start).map(|s| s.phase) == Some(phase))
                    .map(|c| c.seconds)
                    .collect();
                in_phase.iter().sum::<f64>() / in_phase.len().max(1) as f64
            };
            if seconds >= 300.0 {
                assert!(mean(Phase::Work) > mean(Phase::Arrival) + 3.0);
            }
        }
    }

    /// `C28`: the harmony moves in phrases. No voicing is held past its
    /// slot, no root past two; home comes back within eight chords; and
    /// three minutes anywhere hold at least three roots.
    #[test]
    fn c28_the_harmony_moves_and_comes_home() {
        for practice in Practice::ALL.into_iter().chain([Practice::Focus]) {
            for seed in 0..12 {
                let score = compose(&request(seed, practice, Listening::Headphones, 1_200.0))
                    .expect("composes");
                let what = format!("{practice:?} {seed}");
                let home = score.key.tonic;
                let chords = &score.chords;
                assert!(
                    chords.windows(2).all(|w| w[0].notes != w[1].notes),
                    "{what}"
                );
                assert!(
                    chords
                        .windows(3)
                        .all(|w| w[0].root != w[1].root || w[1].root != w[2].root),
                    "{what}: a root held"
                );
                assert!(
                    chords
                        .windows(2 * PHRASE_LEN)
                        .all(|w| w.iter().any(|c| c.root == home)),
                    "{what}: lost"
                );
                for (i, first) in chords.iter().enumerate() {
                    if first.start + 180.0 > 1_200.0 {
                        break;
                    }
                    let roots: std::collections::BTreeSet<u8> = chords[i..]
                        .iter()
                        .take_while(|c| c.start < first.start + 180.0)
                        .map(|c| c.root)
                        .collect();
                    assert!(
                        roots.len() >= 3,
                        "{what} at {}: {roots:?} {:?}",
                        first.start,
                        chords[i.saturating_sub(3)..(i + 14).min(chords.len())]
                            .iter()
                            .map(|c| (c.start as u32, c.root, c.quality))
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
    }

    #[test]
    fn c15_no_dominant_seventh_and_no_v_to_i() {
        for seed in 0..8 {
            for practice in Practice::ALL {
                let score = compose(&request(seed, practice, Listening::Headphones, 600.0))
                    .expect("composes");
                for pair in score.chords.windows(2) {
                    assert_ne!(pair[1].quality, Quality::Dominant7);
                    assert_ne!(pair[1].quality, Quality::Diminished);
                    let from = Chord {
                        root: pair[0].root,
                        quality: pair[0].quality,
                    };
                    let to = Chord {
                        root: pair[1].root,
                        quality: pair[1].quality,
                    };
                    assert!(!is_strong_cadence(score.key, from, to));
                }
            }
        }
    }

    /// `C17`: the induction settles, its chords' roughness over the drone
    /// level or falling; and (`C18`) the roughness follows the arc over the
    /// session.
    #[test]
    fn c17_the_induction_never_grows_rougher() {
        for practice in Practice::ALL {
            for seed in 0..12 {
                let score = compose(&request(seed, practice, Listening::Headphones, 600.0))
                    .expect("composes");
                let model =
                    TensionModel::new(score.key, &score.drone, Register::above(&score.drone));
                let induction: Vec<f64> = score
                    .chords
                    .iter()
                    .filter(|c| {
                        score
                            .arc
                            .section_at(c.start + 0.5 * c.seconds)
                            .is_some_and(|s| s.phase == Phase::Induction)
                    })
                    .map(|c| model.rough_level(&c.notes))
                    .collect();
                // Its change over the phase (least-squares slope × length),
                // as the bench measures it: level or falling.
                let steps: Vec<f64> = (0..induction.len()).map(|i| i as f64).collect();
                let change = correlation(&steps, &induction) * spread(&induction)
                    / spread(&steps).max(1e-12)
                    * (induction.len() as f64 - 1.0).max(0.0);
                assert!(
                    change <= 0.05,
                    "{practice:?} {seed}: {change:.2} {induction:?}"
                );
                let rough: Vec<f64> = score
                    .chords
                    .iter()
                    .map(|c| model.rough_level(&c.notes))
                    .collect();
                let target: Vec<f64> = score.chords.iter().map(|c| c.target_tension).collect();
                let r = correlation(&rough, &target);
                assert!(r > 0.5, "{practice:?} {seed}: C18 roughness r = {r:.2}");
            }
        }
    }

    fn spread(a: &[f64]) -> f64 {
        let n = a.len() as f64;
        let m = a.iter().sum::<f64>() / n;
        (a.iter().map(|x| (x - m).powi(2)).sum::<f64>() / n).sqrt()
    }

    fn correlation(a: &[f64], b: &[f64]) -> f64 {
        let n = a.len() as f64;
        let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
        let cov: f64 = a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum();
        let va: f64 = a.iter().map(|x| (x - ma).powi(2)).sum();
        let vb: f64 = b.iter().map(|y| (y - mb).powi(2)).sum();
        cov / (va * vb).sqrt().max(1e-12)
    }

    #[test]
    fn tension_falls_from_induction_to_work_and_rises_on_return() {
        let mut falls = Vec::new();
        for seed in 0..24 {
            let score = compose(&request(
                seed,
                Practice::Hypnosis,
                Listening::Headphones,
                1_200.0,
            ))
            .expect("composes");
            let tension = progression_tension(&score);
            let mean = |phase: Phase| {
                let values: Vec<f64> = score
                    .chords
                    .iter()
                    .zip(&tension)
                    .filter(|(c, _)| {
                        score
                            .arc
                            .section_at(c.start + 0.5 * c.seconds)
                            .map(|s| s.phase)
                            == Some(phase)
                    })
                    .map(|(_, t)| *t)
                    .collect();
                values.iter().sum::<f64>() / values.len().max(1) as f64
            };
            let (induction, work, ret) = (
                mean(Phase::Induction),
                mean(Phase::Work),
                mean(Phase::Return),
            );
            falls.push(induction - work);
            assert!(
                induction > work + 0.03,
                "seed {seed}: {induction} vs {work}"
            );
            assert!(ret > work + 0.03, "seed {seed}: {ret} vs {work}");
            // And it tracks the arc on the whole, each phrase's wave aside
            // (`C18`).
            let wave = |values: &[f64]| -> Vec<f64> {
                values
                    .windows(PHRASE_LEN)
                    .map(|w| w.iter().sum::<f64>() / w.len() as f64)
                    .collect()
            };
            let aims: Vec<f64> = score.chords.iter().map(|c| c.target_tension).collect();
            let r = correlation(&wave(&tension), &wave(&aims));
            assert!(r > 0.6, "seed {seed}: r = {r:.2}");
        }
        let fall = falls.iter().sum::<f64>() / falls.len() as f64;
        assert!(fall > 0.08, "the descent, over the seeds: {fall:.3}");
    }

    #[test]
    fn the_same_seed_composes_the_same_score_and_another_one_differs() {
        let a = compose(&request(
            11,
            Practice::Meditation,
            Listening::Headphones,
            600.0,
        ));
        let b = compose(&request(
            11,
            Practice::Meditation,
            Listening::Headphones,
            600.0,
        ));
        assert_eq!(a, b);
        let a = a.expect("composes");
        let differ = (12..16).all(|seed| {
            let c = compose(&request(
                seed,
                Practice::Meditation,
                Listening::Headphones,
                600.0,
            ))
            .expect("composes");
            c.key != a.key || c.chords != a.chords
        });
        assert!(differ);
    }

    #[test]
    fn voice_leading_stays_close_and_in_register() {
        let score = compose(&request(5, Practice::Hypnosis, Listening::Speaker, 1_200.0))
            .expect("composes");
        let register = Register::above(&score.drone);
        for pair in score.chords.windows(2) {
            let moved = voice_leading(&pair[0].notes, &pair[1].notes);
            assert!(moved <= 10.0, "{:?} -> {:?}", pair[0].notes, pair[1].notes);
        }
        for c in &score.chords {
            assert!(
                c.notes
                    .iter()
                    .all(|n| (register.low..=register.high).contains(n))
            );
        }
        // The progression starts and ends on the tonic.
        assert_eq!(score.chords.first().map(|c| c.root), Some(score.key.tonic));
        assert_eq!(score.chords.last().map(|c| c.root), Some(score.key.tonic));
    }

    #[test]
    fn the_drone_and_carrier_sit_in_the_key() {
        for seed in 0..16 {
            let score = compose(&request(
                seed,
                Practice::Sleep,
                Listening::Headphones,
                600.0,
            ))
            .expect("composes");
            assert_eq!(score.drone.len(), 2);
            assert!((36..=43).contains(&score.drone[0]) || (32..36).contains(&score.drone[0]));
            let carrier = score.beat.carrier_hz().expect("a beat");
            assert!((150.0..=300.0).contains(&carrier), "C5: {carrier}");
            let pc = (crate::domain::pitch::midi_of(carrier).round() as u8) % 12;
            assert!(pc == score.key.tonic || pc == (score.key.tonic + 7) % 12);
        }
    }

    #[test]
    fn s2_the_beat_glides_from_its_band_to_the_floor() {
        let score = compose(&request(
            1,
            Practice::Hypnosis,
            Listening::Headphones,
            1_800.0,
        ))
        .expect("composes");
        assert_eq!(score.beat.hz_at(0.0), Some(10.0));
        let work = score
            .arc
            .sections
            .iter()
            .find(|s| s.phase == Phase::Work)
            .expect("a work phase");
        let mid = score.beat.hz_at(0.5 * (work.start + work.end)).expect("hz");
        assert!((mid - 6.0).abs() < 0.05, "theta in the work: {mid}");
        assert!(
            score.beat.hz_at(1_799.0).expect("hz") > 7.0,
            "rises on return"
        );
        for pair in score.beat.points().windows(2) {
            let rate = (pair[1].hz - pair[0].hz).abs() / ((pair[1].at - pair[0].at) / 60.0);
            assert!(rate <= MAX_GLIDE_HZ_PER_MIN);
        }
        let sleep = compose(&request(1, Practice::Sleep, Listening::Headphones, 1_800.0))
            .expect("composes");
        assert!(
            sleep.beat.hz_at(1_790.0).expect("hz") < 4.0,
            "delta for sleep"
        );
    }

    #[test]
    fn c26_fades_are_long_enough() {
        let score = compose(&request(
            2,
            Practice::Hypnosis,
            Listening::Headphones,
            900.0,
        ))
        .expect("composes");
        // As heard: the audible part of the synthesiser's curve.
        let heard = |seconds: f64| seconds * FADE_HEARD_SHARE;
        assert!(heard(score.fade_in) >= 9.0 && heard(score.fade_out) >= 17.0);
        let sleep =
            compose(&request(2, Practice::Sleep, Listening::Headphones, 900.0)).expect("composes");
        assert!(heard(sleep.fade_out) >= 65.0);
    }

    #[test]
    fn a_preferred_mode_is_kept() {
        let mut r = request(9, Practice::Meditation, Listening::Headphones, 300.0);
        r.mode = Some(Mode::MinorPentatonic);
        let score = compose(&r).expect("composes");
        assert_eq!(score.key.mode, Mode::MinorPentatonic);
    }
}
