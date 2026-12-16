//! Writes a sound to work by to a WAV file, to listen to it.
//!
//! `cargo run --release -p focusscore-performer --example listen -- OUT.wav
//! [music|brown|coherence|meditation|hypnosis|sleep] [endless|pomodoro] [beat] [SECONDS] [SKIP_SECONDS]`

use std::io::Write;

use focusscore_core::application::perform::Player;
use focusscore_core::domain::composer::Composer;
use focusscore_core::domain::focus::{Ambiance, FocusRequest};
use focusscore_performer::Synth;

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.first().cloned().unwrap_or_else(|| "focus.wav".into());
    let has = |word: &str| args.iter().any(|a| a == word);
    let numbers: Vec<f64> = args.iter().filter_map(|a| a.parse().ok()).collect();
    let seconds = numbers.first().copied().unwrap_or(180.0);
    let skip = numbers.get(1).copied().unwrap_or(0.0);
    let request = FocusRequest {
        seed: 1,
        ambiance: [
            ("brown", Ambiance::Brown),
            ("coherence", Ambiance::Coherence),
            ("meditation", Ambiance::Meditation),
            ("hypnosis", Ambiance::Hypnosis),
            ("sleep", Ambiance::Sleep),
        ]
        .into_iter()
        .find(|(word, _)| has(word))
        .map_or(Ambiance::Music, |(_, ambiance)| ambiance),
        pomodoro: has("pomodoro"),
        beat: has("beat"),
    };
    let mut player = Player::new(Composer::new(request), Synth::new(request.seed));
    let rate = 48_000usize;
    let mut l = vec![0.0f32; rate];
    let mut r = vec![0.0f32; rate];
    let started = std::time::Instant::now();
    for _ in 0..skip as usize {
        player.fill(&mut l, &mut r);
    }
    let frames = (seconds as usize) * rate;
    let mut pcm = Vec::with_capacity(frames * 4);
    for _ in 0..seconds as usize {
        player.fill(&mut l, &mut r);
        for (a, b) in l.iter().zip(&r) {
            for s in [a, b] {
                pcm.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
            }
        }
    }
    let took = started.elapsed().as_secs_f64();
    eprintln!(
        "{:.0} s of sound in {took:.1} s: {:.0}× real time",
        seconds + skip,
        (seconds + skip) / took
    );
    let mut file = std::fs::File::create(out)?;
    let data = pcm.len() as u32;
    file.write_all(b"RIFF")?;
    file.write_all(&(36 + data).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&2u16.to_le_bytes())?;
    file.write_all(&(rate as u32).to_le_bytes())?;
    file.write_all(&(rate as u32 * 4).to_le_bytes())?;
    file.write_all(&4u16.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&data.to_le_bytes())?;
    file.write_all(&pcm)?;
    Ok(())
}
