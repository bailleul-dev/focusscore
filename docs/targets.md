# What the sound aims at

The code names two kinds of rules. **F1–F9** are invariants: each has a test
that names it. **C1–C28** are targets drawn from the research the composer
was built on; each comment that cites one says where the code honours it.
The degree says how sure we are: *established* (measured, agreed),
*plausible* (studies point that way), *convention* (a choice, worth
comparing by ear).

## Invariants of a sound to work by

| Id | Invariant |
|---|---|
| F1 | A pomodoro's blocks follow each other with no gap from 0 to its end, alternate work and pause, count 4 rounds of 25 min work, 5 min pause and a 15 min long pause. An endless sound is one block of work. |
| F2 | The rendered hour of an endless sound loops without a seam: its end runs on into its start with no jump in level. |
| F3 | No binaural beat without headphones; with them, it stays within 1–30 Hz on a 100–500 Hz carrier. |
| F5 | The composer is deterministic: the same request, seed and controls give the same score. |
| F6 | Composing by blocks changes nothing: a span's score is the same, cut into blocks of any size or composed at once. |
| F7 | The sound is continuous from one block to the next: no jump in level, no click where they meet. |
| F8 | A pomodoro's markers are those of F1, in order and at the same instants, and a bell rings at each marker after the first. |
| F9 | A coherence guides the breath from its third breath on: in over 4 s, out over 6 s, every 10 s without drift. No other ambiance does. |

F4 belonged to a server that rendered files, and is gone.

## Targets

### The voice (guided sessions)

| Id | Target | Degree |
|---|---|---|
| C1 | The voice takes 60–80 % of a hypnosis session, 30–50 % of a meditation. | convention |
| C2 | 90–120 words a minute on average, slower while deepening. | convention |
| C3 | 2–8 s between sentences, up to 30 s in a meditation. | convention |
| C4 | The voice at least 12 dB above the background (short-term loudness) while it speaks. | established for intelligibility |

### The beat

| Id | Target | Degree |
|---|---|---|
| C5 | Carrier 100–500 Hz, ideally 150–300 Hz. | convention |
| C6 | Beat 1–30 Hz, within 0.1 Hz of the score, after encoding too. | convention |
| C7 | The beat glides continuously, at most 1 Hz a minute. | convention |
| C8 | The carrier 10–20 dB under the rest of the background: a colour, not a whistle. | convention |
| C9 | Both channels independent end to end: never joint stereo, never mono. | established |
| C10 | Without headphones, a monaural or isochronic envelope: its depth and rate are measured. | convention |

### The music

| Id | Target | Degree |
|---|---|---|
| C11 | ≤ 60 BPM, or no perceptible pulse (Bernardi et al., 2006). | plausible |
| C12 | A slow swell, a breath of 8–12 s, about 6 a minute: the resonance of heart-rate variability, ≈ 0.1 Hz (Lehrer & Gevirtz, 2014). | plausible |
| C13 | A change of chord every 8–20 s. | convention |
| C14 | Gentle modes: Ionian, Lydian, Mixolydian, Dorian, pentatonic; sus2, sus4, add9, maj7 chords, open fifths. | convention |
| C15 | No pressing dominant–tonic (V7→I), no pulling leading tone. | convention |
| C16 | No note outside the section's mode. | convention |
| C17 | Low, steady sensory roughness, falling during an induction (Plomp & Levelt, 1965; Sethares, 1993). | plausible |
| C18 | The music's tension curve correlates with the session's aimed one (Lerdahl & Krumhansl, 2007; Farbood, 2012). | plausible |
| C19 | The tension slopes the same way as the aim, phase by phase. | plausible |
| C28 | The harmony moves in phrases: three or four chords that leave home, go further and come back (home, relative, departure, tension: Riemann's functions read modally; one wave of tension and release a phrase, Lerdahl & Jackendoff, 1983). The notes change at every chord, a root lasts two chords at most, home comes back within eight, three minutes hold at least three roots. Deeper, phrases stay nearer home. | convention |

C18 is about minutes, C28 about phrases: the wave of a phrase rides on the arc,
so the tension is to be compared with the arc once averaged over a phrase.

### Spectrum and mix

| Id | Target | Degree |
|---|---|---|
| C20 | Background spectral slope −12 to −3 dB/octave, from pink noise to darker than brown. | convention |
| C21 | Background energy at 2–5 kHz at least 20 dB under that at 100–500 Hz. | convention |
| C22 | Background spectral centroid under 1,500 Hz, lower while deepening. | plausible |
| C23 | Integrated loudness −20 LUFS ± 2 (EBU R 128, ITU-R BS.1770). | established for the measure |
| C24 | True peak ≤ −1 dBTP. | established |
| C25 | Loudness range ≤ 8 LU: nothing startles. | convention |
| C26 | Fades: in ≥ 8 s, out ≥ 15 s (≥ 60 s for sleep), measured as heard, from −40 dB to −1.5 dB of the steady level. | convention |
| C27 | No click: no sample jump above the threshold, no unwanted digital silence. | established |

The background does not duck under the voice, since a movement in level
pulls the listener out of a trance. While the voice speaks, a soft slow dip
forms in its band (−12 dB at 1 kHz, wide, formed in 0.8 s, filled in 2.5 s),
and the music stays 12 LU under the voice.
