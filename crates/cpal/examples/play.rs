//! Plays a sound to work by on the default output.
//!
//! `cargo run --release -p focusscore-cpal --example play -- [brown] [pomodoro] [beat]`

use focusscore::{Ambiance, FocusRequest, FocusSound};

fn main() -> Result<(), focusscore_cpal::OutputError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |word: &str| args.iter().any(|a| a == word);
    let playing = focusscore_cpal::play(FocusSound::new(FocusRequest {
        seed: 7,
        ambiance: if has("brown") {
            Ambiance::Brown
        } else {
            Ambiance::Music
        },
        pomodoro: has("pomodoro"),
        beat: has("beat"),
    }))?;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        let block = playing.current().map(|m| m.name).unwrap_or_default();
        println!("{:>7.1} s {block}", playing.position());
    }
}
