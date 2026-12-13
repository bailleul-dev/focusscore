//! Composes, renders and masters a session's background, then writes it as a
//! 16-bit stereo WAV to listen to.
//!
//! ```text
//! cargo run --release -p focusscore-core --example preview -- OUT.wav \
//!     [--seconds 60] [--seed 1] [--practice hypnosis|meditation|sleep|coherence] \
//!     [--speaker]
//! ```
//!
//! With `--seconds 1200` it also says how long a 20 min render takes.

use std::io::Write;
use std::time::Instant;

use focusscore_core::domain::arc::{Arc, Phase};
use focusscore_core::domain::compose::{Practice, Request, compose, progression_tension};
use focusscore_core::domain::loudness::{integrated_loudness, true_peak_db};
use focusscore_core::domain::mix::mix;
use focusscore_core::domain::pcm::Stereo;
use focusscore_core::domain::pitch::NAMES;
use focusscore_core::domain::score::Listening;
use focusscore_core::domain::synth::render;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut out: Option<String> = None;
    let (mut seconds, mut seed) = (60.0, 1u64);
    let mut practice = Practice::Hypnosis;
    let mut listening = Listening::Headphones;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seconds" => seconds = args.next().ok_or("--seconds needs a value")?.parse()?,
            "--seed" => seed = args.next().ok_or("--seed needs a value")?.parse()?,
            "--practice" => {
                practice = match args.next().as_deref() {
                    Some("meditation") => Practice::Meditation,
                    Some("sleep") => Practice::Sleep,
                    Some("coherence") => Practice::Coherence,
                    Some("focus") => Practice::Focus,
                    _ => Practice::Hypnosis,
                }
            }
            "--speaker" => listening = Listening::Speaker,
            path => out = Some(path.to_owned()),
        }
    }
    let phases: &[(Phase, f64)] = match practice {
        Practice::Hypnosis => &[
            (Phase::Arrival, 0.08),
            (Phase::Induction, 0.17),
            (Phase::Deepening, 0.17),
            (Phase::Work, 0.38),
            (Phase::Anchor, 0.1),
            (Phase::Return, 0.1),
        ],
        Practice::Meditation => &[
            (Phase::Arrival, 0.1),
            (Phase::Induction, 0.2),
            (Phase::Work, 0.6),
            (Phase::Return, 0.1),
        ],
        Practice::Sleep => &[
            (Phase::Arrival, 0.1),
            (Phase::Induction, 0.2),
            (Phase::Deepening, 0.2),
            (Phase::Work, 0.5),
        ],
        Practice::Coherence => &[
            (Phase::Arrival, 0.1),
            (Phase::Induction, 0.15),
            (Phase::Work, 0.65),
            (Phase::Return, 0.1),
        ],
        // A sound to work by: one section of work.
        Practice::Focus => &[(Phase::Work, 1.0)],
    };
    let request = Request {
        seed,
        listening,
        practice,
        arc: Arc::standard(seconds, phases)?,
        speech: Vec::new(),
        mode: None,
    };

    let started = Instant::now();
    let score = compose(&request)?;
    let composed = started.elapsed();
    let music = render(&score);
    let rendered = started.elapsed();
    let mixed = mix(&music, &[], &[]);
    let mastered = started.elapsed();

    println!(
        "{} {:?}, drone {:?}, beat {:?} Hz on {:.1} Hz",
        NAMES[usize::from(score.key.tonic)],
        score.key.mode,
        score.drone,
        score.beat.hz_at(0.0),
        score.beat.carrier_hz().unwrap_or(0.0)
    );
    for (c, t) in score.chords.iter().zip(progression_tension(&score)) {
        println!(
            "{:7.1} s {:>7} {:?} tension {t:.2} (aim {:.2})",
            c.start,
            c.name(),
            c.notes,
            c.target_tension
        );
    }
    println!(
        "compose {:.2} s, render {:.2} s, mix {:.2} s for {seconds} s of audio",
        composed.as_secs_f64(),
        (rendered - composed).as_secs_f64(),
        (mastered - rendered).as_secs_f64()
    );
    println!(
        "{:.1} LUFS, {:.1} dBTP",
        integrated_loudness(&mixed).unwrap_or(f64::NEG_INFINITY),
        true_peak_db(&mixed)
    );
    if let Some(path) = out {
        write_wav(&path, &mixed)?;
        println!("wrote {path}");
    }
    Ok(())
}

/// 16-bit PCM WAV, interleaved.
fn write_wav(path: &str, audio: &Stereo) -> std::io::Result<()> {
    let samples = audio.interleaved();
    let data = (samples.len() * 2) as u32;
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + data).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&audio.rate.to_le_bytes())?;
    out.write_all(&(audio.rate * 4).to_le_bytes())?;
    out.write_all(&4u16.to_le_bytes())?;
    out.write_all(&16u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data.to_le_bytes())?;
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.write_all(&v.to_le_bytes())?;
    }
    out.flush()
}
