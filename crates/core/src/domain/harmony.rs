//! Harmony: the composer's vocabulary of calm chords and the measures it
//! steers by:
//!
//! - tonal distance in Chew's spiral array (how far a chord's centre of effect
//!   lies from the key's);
//! - Lerdahl's chord distance (*Tonal Pitch Space*): how far one chord moves
//!   to the next;
//! - sensory roughness after Plomp & Levelt, in Sethares' parametrisation,
//!   over the partials of the voiced notes and the drone;
//! - voice leading at the smallest total motion, in a register that keeps low
//!   notes apart.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::FRAC_PI_2;

use super::pitch::{Key, Midi, Quality, hz, pitch_class};

/// A chord: a root pitch class and a quality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    /// Root pitch class, 0 = C.
    pub root: u8,
    /// Colour.
    pub quality: Quality,
}

/// The qualities a calm score may use (`C14`): never a dominant seventh nor a
/// diminished triad (`C15`).
pub const CALM_QUALITIES: [Quality; 9] = [
    Quality::Major,
    Quality::Minor,
    Quality::Sus2,
    Quality::Sus4,
    Quality::Fifth,
    Quality::Add9,
    Quality::MinorAdd9,
    Quality::Major7,
    Quality::Minor7,
];

impl Chord {
    /// The chord's pitch classes, sorted.
    pub fn pitch_classes(self) -> Vec<u8> {
        self.quality.pitch_classes(self.root)
    }

    /// Whether the chord has a major third above its root.
    fn has_major_third(self) -> bool {
        self.quality.intervals().contains(&4)
    }
}

/// Every calm chord of the key: rooted on a degree of the mode, with all its
/// notes in the mode (S3).
pub fn vocabulary(key: Key) -> Vec<Chord> {
    let mut chords = Vec::new();
    for degree in key.mode.intervals() {
        let root = (key.tonic + degree) % 12;
        for quality in CALM_QUALITIES {
            let chord = Chord { root, quality };
            if chord
                .pitch_classes()
                .iter()
                .all(|pc| key.mode.contains(key.tonic, *pc))
            {
                chords.push(chord);
            }
        }
    }
    chords
}

/// A dominant resolving onto the tonic (V→I, `C15`): what a calm score never
/// does.
pub fn is_strong_cadence(key: Key, from: Chord, to: Chord) -> bool {
    from.root == (key.tonic + 7) % 12 && from.has_major_third() && to.root == key.tonic % 12
}

// ---------------------------------------------------------------------------
// Chew's spiral array.

/// Rise per fifth of the spiral (Chew's calibration, h = √(2/15)).
const SPIRAL_RISE: f64 = 0.365_148_371_670_110_7;

/// A point in the spiral array.
pub type SpiralPoint = [f64; 3];

/// The position of `pc` on the line of fifths, spelled around the key's
/// tonic (tonic = 0, F-side negative, sharp side up to the tritone).
fn fifths_index(tonic: u8, pc: u8) -> i32 {
    let rel = i32::from((pc + 12 - tonic % 12) % 12);
    let k = (rel * 7).rem_euclid(12);
    if k > 6 { k - 12 } else { k }
}

/// The spiral position of fifths index `k`.
fn spiral(k: i32) -> SpiralPoint {
    let a = f64::from(k) * FRAC_PI_2;
    [a.sin(), a.cos(), f64::from(k) * SPIRAL_RISE]
}

fn distance(a: SpiralPoint, b: SpiralPoint) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// A chord's centre of effect: the weighted centroid of its notes, the root
/// heaviest, then the fifth, then the other tones (Chew's 0.536 / 0.274 /
/// 0.19, the last share split among the colour tones).
pub fn chord_centre(key: Key, chord: Chord) -> SpiralPoint {
    let pcs = chord.pitch_classes();
    let fifth = (chord.root + 7) % 12;
    let has_fifth = pcs.contains(&fifth);
    let others = pcs
        .iter()
        .filter(|pc| **pc != chord.root && **pc != fifth)
        .count();
    let other_share = if has_fifth { 0.19 } else { 0.19 + 0.274 };
    let mut centre = [0.0; 3];
    let mut total = 0.0;
    for pc in &pcs {
        let w = if *pc == chord.root {
            0.536
        } else if *pc == fifth {
            0.274
        } else {
            other_share / others.max(1) as f64
        };
        let p = spiral(fifths_index(key.tonic, *pc));
        for (c, x) in centre.iter_mut().zip(p) {
            *c += w * x;
        }
        total += w;
    }
    centre.map(|c| c / total)
}

/// The key's centre of effect, after Chew: its tonic, dominant and
/// subdominant chords weighted 0.536 / 0.274 / 0.19, each with the third the
/// mode gives it (major if the mode has it, else minor, else the tonic's).
pub fn key_centre(key: Key) -> SpiralPoint {
    let tonic = key.tonic % 12;
    let has = |rel: u8| key.mode.contains(tonic, (tonic + rel) % 12);
    let tonic_major = has(4);
    let triad = |degree: u8| {
        let quality = if has(degree + 4) {
            Quality::Major
        } else if has(degree + 3) {
            Quality::Minor
        } else if tonic_major {
            Quality::Major
        } else {
            Quality::Minor
        };
        chord_centre(
            key,
            Chord {
                root: (tonic + degree) % 12,
                quality,
            },
        )
    };
    let (i, v, iv) = (triad(0), triad(7), triad(5));
    [0, 1, 2].map(|k| 0.536 * i[k] + 0.274 * v[k] + 0.19 * iv[k])
}

/// How far a chord lies from the key's centre in the spiral array.
pub fn tonal_distance(key: Key, chord: Chord) -> f64 {
    distance(chord_centre(key, chord), key_centre(key))
}

// ---------------------------------------------------------------------------
// Lerdahl's chord distance.

/// How deep `pc` sits in a chord's basic space: root 5, fifth 4, other chord
/// tones 3, the rest of the mode 2, chromatic 1.
fn depth(key: Key, chord: Chord, pc: u8) -> u32 {
    let pcs = chord.pitch_classes();
    if pc == chord.root {
        5
    } else if pc == (chord.root + 7) % 12 && pcs.contains(&pc) {
        4
    } else if pcs.contains(&pc) {
        3
    } else if key.mode.contains(key.tonic, pc) {
        2
    } else {
        1
    }
}

/// Lerdahl's δ(x→y) = i + j + k within one key (i = 0): `j` the steps between
/// the roots on the (diatonic) circle of fifths, `k` the elements of y's basic
/// space that x's does not have.
pub fn chord_distance(key: Key, from: Chord, to: Chord) -> u32 {
    let intervals = key.mode.intervals();
    let degree = |root: u8| {
        let rel = (root + 12 - key.tonic % 12) % 12;
        intervals.iter().position(|i| *i == rel)
    };
    let j = match (intervals.len(), degree(from.root), degree(to.root)) {
        (7, Some(a), Some(b)) => {
            let d = ((b as i32 - a as i32) * 2).rem_euclid(7) as u32;
            d.min(7 - d)
        }
        _ => {
            let n = ((i32::from(to.root) - i32::from(from.root)) * 7).rem_euclid(12) as u32;
            n.min(12 - n)
        }
    };
    let k: u32 = (0..12u8)
        .map(|pc| depth(key, to, pc).saturating_sub(depth(key, from, pc)))
        .sum();
    j + k
}

// ---------------------------------------------------------------------------
// Roughness.

/// The relative amplitudes of the partials the roughness is computed over:
/// those of the pad's timbre (see the synthesiser), first six.
pub const PARTIALS: [f64; 6] = [1.0, 0.55, 0.32, 0.2, 0.12, 0.08];

/// The sensory roughness of notes sounding together (Plomp & Levelt, after
/// Sethares): the sum over pairs of partials of different notes of
/// `min(a1, a2)·(e^(−b1·s·Δf) − e^(−b2·s·Δf))`.
pub fn roughness(notes: &[Midi]) -> f64 {
    const DSTAR: f64 = 0.24;
    const S1: f64 = 0.0207;
    const S2: f64 = 18.96;
    const B1: f64 = 3.51;
    const B2: f64 = 5.75;
    let partials: Vec<(usize, f64, f64)> = notes
        .iter()
        .enumerate()
        .flat_map(|(i, n)| {
            let f0 = hz(*n);
            PARTIALS
                .iter()
                .enumerate()
                .map(move |(k, a)| (i, f0 * (k + 1) as f64, *a))
        })
        .collect();
    let mut total = 0.0;
    for (x, (ni, fi, ai)) in partials.iter().enumerate() {
        for (nj, fj, aj) in &partials[x + 1..] {
            if ni == nj {
                continue;
            }
            let s = DSTAR / (S1 * fi.min(*fj) + S2);
            let df = (fi - fj).abs();
            total += ai.min(*aj) * ((-B1 * s * df).exp() - (-B2 * s * df).exp());
        }
    }
    total
}

// ---------------------------------------------------------------------------
// Register and voice leading.

/// Where chords are voiced: above the drone, two octaves wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register {
    /// Lowest note.
    pub low: Midi,
    /// Highest note.
    pub high: Midi,
}

impl Register {
    /// The register over a drone: from a major third above its top note, two
    /// octaves up (about C3 to C5).
    pub fn above(drone: &[Midi]) -> Self {
        let top = drone.iter().copied().max().unwrap_or(43);
        let low = top.saturating_add(4).max(45);
        Self {
            low,
            high: low.saturating_add(24),
        }
    }

    fn centre(self) -> f64 {
        0.5 * (f64::from(self.low) + f64::from(self.high)) + 1.0
    }
}

/// Whether a voicing (sorted, low to high) keeps its low notes apart: no
/// semitone anywhere, no second under G3, at least a fifth under E3, and no
/// more than two octaves from bottom to top.
fn well_spaced(notes: &[Midi]) -> bool {
    for pair in notes.windows(2) {
        let (lo, hi) = (pair[0], pair[1]);
        let gap = hi.saturating_sub(lo);
        if gap < 2 || (lo < 55 && gap < 3) || (lo < 52 && gap < 7) {
            return false;
        }
    }
    spread(notes) <= 24
}

fn spread(notes: &[Midi]) -> u8 {
    notes.last().unwrap_or(&0) - notes.first().unwrap_or(&0)
}

/// Every well-spaced voicing of `chord` within `register`: each chord tone
/// once (a fifth chord doubles its root or its fifth), sorted, without
/// duplicates.
pub fn voicings(chord: Chord, register: Register) -> Vec<Vec<Midi>> {
    let tones = chord.pitch_classes();
    if tones.len() < 3 {
        let mut found = Vec::new();
        for doubled in &tones {
            let mut three = tones.clone();
            three.push(*doubled);
            for v in voicings_of(&three, register) {
                if !found.contains(&v) {
                    found.push(v);
                }
            }
        }
        found.sort();
        return found;
    }
    voicings_of(&tones, register)
}

fn voicings_of(tones: &[u8], register: Register) -> Vec<Vec<Midi>> {
    let options: Vec<Vec<Midi>> = tones
        .iter()
        .map(|pc| {
            (register.low..=register.high)
                .filter(|n| pitch_class(*n) == *pc)
                .collect()
        })
        .collect();
    let mut found: Vec<Vec<Midi>> = Vec::new();
    let mut pick = vec![0usize; options.len()];
    if options.iter().any(Vec::is_empty) {
        return found;
    }
    loop {
        let mut notes: Vec<Midi> = pick.iter().zip(&options).map(|(i, o)| o[*i]).collect();
        notes.sort_unstable();
        let distinct = notes.windows(2).all(|w| w[0] != w[1]);
        if distinct && well_spaced(&notes) && !found.contains(&notes) {
            found.push(notes);
        }
        // Next combination.
        let mut slot = 0;
        loop {
            if slot == pick.len() {
                found.sort();
                return found;
            }
            pick[slot] += 1;
            if pick[slot] < options[slot].len() {
                break;
            }
            pick[slot] = 0;
            slot += 1;
        }
    }
}

/// The total motion, in semitones, from one voicing to the next: voice by
/// voice when they have as many notes, otherwise each note to the nearest
/// note of the other chord, both ways, halved.
pub fn voice_leading(from: &[Midi], to: &[Midi]) -> f64 {
    if from.len() == to.len() {
        return from
            .iter()
            .zip(to)
            .map(|(a, b)| f64::from(a.abs_diff(*b)))
            .sum();
    }
    let nearest = |n: Midi, other: &[Midi]| {
        other
            .iter()
            .map(|m| f64::from(n.abs_diff(*m)))
            .fold(f64::INFINITY, f64::min)
    };
    let there: f64 = from.iter().map(|n| nearest(*n, to)).sum();
    let back: f64 = to.iter().map(|n| nearest(*n, from)).sum();
    0.5 * (there + back)
}

/// The voicing of `chord` closest to `previous` (or centred in the register
/// when there is none), staying near the register's centre.
pub fn lead(previous: Option<&[Midi]>, chord: Chord, register: Register) -> Option<Vec<Midi>> {
    lead_among(previous, &voicings(chord, register), register)
}

/// How far a voicing is from `previous` and from the register's centre.
fn lead_cost(previous: Option<&[Midi]>, voicing: &[Midi], register: Register) -> f64 {
    let centre = register.centre();
    let mean = voicing.iter().map(|n| f64::from(*n)).sum::<f64>() / voicing.len() as f64;
    match previous {
        Some(p) => voice_leading(p, voicing) + 0.25 * (mean - centre).abs(),
        None => (mean - centre).abs() + 0.15 * (f64::from(spread(voicing)) - 12.0).abs(),
    }
}

/// [`lead`] among voicings computed beforehand (see [`voicings`]).
pub fn lead_among(
    previous: Option<&[Midi]>,
    voicings: &[Vec<Midi>],
    register: Register,
) -> Option<Vec<Midi>> {
    let mut best: Option<(f64, &Vec<Midi>)> = None;
    for v in voicings {
        let cost = lead_cost(previous, v, register);
        if best.as_ref().is_none_or(|(c, _)| cost < *c - 1e-12) {
            best = Some((cost, v));
        }
    }
    best.map(|(_, v)| v.clone())
}

/// The furthest the voices move from one chord to the next, semitones in
/// all.
pub const FURTHEST_LEAD: f64 = 10.0;

/// The `count` voicings of a chord [`lead_among`] likes best, the best first.
pub fn nearest(
    previous: Option<&[Midi]>,
    voicings: &[Vec<Midi>],
    register: Register,
    count: usize,
) -> Vec<Vec<Midi>> {
    let mut ranked: Vec<(f64, &Vec<Midi>)> = voicings
        .iter()
        .map(|v| (lead_cost(previous, v, register), v))
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    ranked
        .into_iter()
        .take(count)
        .map(|(_, v)| v.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Tension.

/// The composer's model of tonal tension (Lerdahl & Krumhansl 2007, Farbood
/// 2012, reduced to what a calm score needs): a chord's distance from the
/// key's centre, its roughness over the drone, and how far it moved from the
/// previous chord, each normalised over the key's vocabulary.
#[derive(Debug, Clone)]
pub struct TensionModel {
    key: Key,
    drone: Vec<Midi>,
    register: Register,
    vocabulary: Vec<Chord>,
    tonal: (f64, f64),
    rough: (f64, f64),
    cache: RefCell<HashMap<Vec<Midi>, f64>>,
    distances: RefCell<HashMap<(Chord, Chord), u32>>,
    centres: RefCell<HashMap<Chord, f64>>,
}

/// Lerdahl distances at or above this count as full motion.
const FULL_MOTION: f64 = 12.0;

impl TensionModel {
    /// The model for a key, its drone, and the register chords are voiced in.
    pub fn new(key: Key, drone: &[Midi], register: Register) -> Self {
        let vocabulary: Vec<Chord> = vocabulary(key)
            .into_iter()
            .filter(|c| !voicings(*c, register).is_empty())
            .collect();
        let mut model = Self {
            key,
            drone: drone.to_vec(),
            register,
            vocabulary,
            tonal: (0.0, 1.0),
            rough: (0.0, 1.0),
            cache: RefCell::new(HashMap::new()),
            distances: RefCell::new(HashMap::new()),
            centres: RefCell::new(HashMap::new()),
        };
        let tonal: Vec<f64> = model
            .vocabulary
            .iter()
            .map(|c| tonal_distance(key, *c))
            .collect();
        let rough: Vec<f64> = model
            .vocabulary
            .iter()
            .filter_map(|c| lead(None, *c, register))
            .map(|v| model.roughness(&v))
            .collect();
        model.tonal = span(&tonal);
        model.rough = span(&rough);
        model
    }

    /// The key.
    pub fn key(&self) -> Key {
        self.key
    }

    /// The register chords are voiced in.
    pub fn register(&self) -> Register {
        self.register
    }

    /// The calm chords of the key that have a voicing in the register.
    pub fn vocabulary(&self) -> &[Chord] {
        &self.vocabulary
    }

    /// Roughness of a voicing over the drone (memoised).
    pub fn roughness(&self, notes: &[Midi]) -> f64 {
        if let Some(r) = self.cache.borrow().get(notes) {
            return *r;
        }
        let mut all = self.drone.clone();
        all.extend_from_slice(notes);
        let r = roughness(&all);
        self.cache.borrow_mut().insert(notes.to_vec(), r);
        r
    }

    /// A chord's distance from the key's centre on the vocabulary's scale: 0
    /// for the nearest chord, 1 for the farthest.
    pub fn tonal_level(&self, chord: Chord) -> f64 {
        let tonal = *self
            .centres
            .borrow_mut()
            .entry(chord)
            .or_insert_with(|| tonal_distance(self.key, chord));
        normalise(tonal, self.tonal)
    }

    /// The roughness of a voicing over the drone on the vocabulary's scale:
    /// 0 for its smoothest chord, 1 for its roughest (up to 1.5 beyond).
    pub fn rough_level(&self, notes: &[Midi]) -> f64 {
        normalise(self.roughness(notes), self.rough).min(1.5)
    }

    /// The tension of `chord`, voiced as `notes`, after `previous`: about 0
    /// for the tonic held, up to about 1 for the farthest, roughest move.
    pub fn tension(&self, previous: Option<Chord>, chord: Chord, notes: &[Midi]) -> f64 {
        let tonal = self.tonal_level(chord);
        let rough = self.rough_level(notes);
        let motion = previous.map_or(0.0, |p| {
            let d = *self
                .distances
                .borrow_mut()
                .entry((p, chord))
                .or_insert_with(|| chord_distance(self.key, p, chord));
            (f64::from(d) / FULL_MOTION).min(1.0)
        });
        0.5 * tonal + 0.25 * rough + 0.25 * motion
    }
}

fn span(values: &[f64]) -> (f64, f64) {
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if min.is_finite() && max > min {
        (min, max)
    } else {
        (0.0, 1.0)
    }
}

fn normalise(x: f64, (min, max): (f64, f64)) -> f64 {
    ((x - min) / (max - min)).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::pitch::Mode;

    const C_MAJOR: Key = Key {
        tonic: 0,
        mode: Mode::Ionian,
    };

    fn chord(root: u8, quality: Quality) -> Chord {
        Chord { root, quality }
    }

    #[test]
    fn the_vocabulary_is_calm_and_in_key() {
        for mode in Mode::ALL {
            let key = Key { tonic: 2, mode };
            let chords = vocabulary(key);
            assert!(!chords.is_empty(), "{mode:?}");
            for c in chords {
                assert!(!matches!(
                    c.quality,
                    Quality::Dominant7 | Quality::Diminished
                ));
                assert!(c.pitch_classes().iter().all(|pc| mode.contains(2, *pc)));
            }
        }
    }

    #[test]
    fn the_tonic_is_nearest_the_key_centre() {
        let tonic = tonal_distance(C_MAJOR, chord(0, Quality::Major));
        for other in [
            chord(5, Quality::Major),
            chord(7, Quality::Major),
            chord(9, Quality::Minor),
            chord(2, Quality::Minor),
            chord(4, Quality::Minor),
        ] {
            assert!(tonal_distance(C_MAJOR, other) > tonic, "{other:?}");
        }
        // A chromatic chord is farther than any diatonic one.
        let far = tonal_distance(C_MAJOR, chord(1, Quality::Major));
        for c in vocabulary(C_MAJOR) {
            assert!(tonal_distance(C_MAJOR, c) < far, "{c:?}");
        }
    }

    #[test]
    fn lerdahl_distances_match_tonal_pitch_space() {
        // δ(I→V) = 1 + 4 = 5 in Lerdahl's tables; δ(I→I) = 0; δ(I→vi) = 3 + 4 = 7.
        let c = chord(0, Quality::Major);
        assert_eq!(chord_distance(C_MAJOR, c, c), 0);
        assert_eq!(chord_distance(C_MAJOR, c, chord(7, Quality::Major)), 5);
        assert_eq!(chord_distance(C_MAJOR, c, chord(5, Quality::Major)), 5);
        assert_eq!(chord_distance(C_MAJOR, c, chord(9, Quality::Minor)), 7);
    }

    #[test]
    fn roughness_follows_plomp_and_levelt() {
        // A semitone is rougher than a third, a third than a fifth, a fifth
        // than an octave.
        let semitone = roughness(&[60, 61]);
        let third = roughness(&[60, 64]);
        let fifth = roughness(&[60, 67]);
        let octave = roughness(&[60, 72]);
        assert!(semitone > third && third > fifth && fifth > octave);
        // The same interval is rougher low than high.
        assert!(roughness(&[40, 44]) > roughness(&[64, 68]));
    }

    #[test]
    fn voicings_keep_low_notes_apart_and_lead_closely() {
        let register = Register { low: 48, high: 72 };
        for v in voicings(chord(0, Quality::Add9), register) {
            assert!(well_spaced(&v), "{v:?}");
            assert!(v.iter().all(|n| (48..=72).contains(n)));
        }
        let c = lead(None, chord(0, Quality::Major), register).expect("a voicing");
        let f = lead(Some(&c), chord(5, Quality::Major), register).expect("a voicing");
        // C to F by common tone and steps: no more than 3 semitones in total.
        assert!(voice_leading(&c, &f) <= 3.0, "{c:?} -> {f:?}");
    }

    #[test]
    fn v_to_i_is_a_strong_cadence() {
        assert!(is_strong_cadence(
            C_MAJOR,
            chord(7, Quality::Major),
            chord(0, Quality::Sus2)
        ));
        assert!(!is_strong_cadence(
            C_MAJOR,
            chord(7, Quality::Sus4),
            chord(0, Quality::Major)
        ));
        assert!(!is_strong_cadence(
            C_MAJOR,
            chord(5, Quality::Major),
            chord(0, Quality::Major)
        ));
    }

    #[test]
    fn the_held_tonic_is_the_least_tense() {
        let drone = [36, 43];
        let model = TensionModel::new(C_MAJOR, &drone, Register::above(&drone));
        let tonic = chord(0, Quality::Major);
        let notes = lead(None, tonic, model.register()).expect("voicing");
        let held = model.tension(Some(tonic), tonic, &notes);
        let e = chord(4, Quality::Minor7);
        let e_notes = lead(Some(&notes), e, model.register()).expect("voicing");
        let away = model.tension(Some(tonic), e, &e_notes);
        assert!(held < 0.2, "{held}");
        assert!(away > held + 0.2, "{away} vs {held}");
    }
}
