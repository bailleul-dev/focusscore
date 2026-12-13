//! # focusscore-cpal
//!
//! Plays a [`FocusSound`] on the system's default output through `cpal`:
//! the reference output for native apps (a game engine included, next to
//! its own audio). The sound is played at its own 48 kHz: the output must
//! take 48 kHz stereo `f32`, which every desktop system does.
//!
//! ```no_run
//! use focusscore::{Ambiance, FocusRequest, FocusSound};
//!
//! let sound = FocusSound::new(FocusRequest {
//!     seed: 7,
//!     ambiance: Ambiance::Music,
//!     pomodoro: false,
//!     beat: false,
//! });
//! let playing = focusscore_cpal::play(sound)?;
//! std::thread::sleep(std::time::Duration::from_secs(10));
//! playing.pause()?;
//! # Ok::<(), focusscore_cpal::OutputError>(())
//! ```

use std::sync::{Arc, Mutex, PoisonError};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SupportedStreamConfigRange};
use focusscore::{FocusSound, Mark, RATE, Scratch};

/// Why the sound cannot be played.
#[derive(Debug, thiserror::Error)]
pub enum OutputError {
    /// The system has no output device.
    #[error("no audio output device")]
    NoDevice,
    /// The device takes no 48 kHz stereo `f32`.
    #[error("the audio output takes no 48 kHz stereo f32 stream")]
    Unsupported,
    /// The system refused.
    #[error("audio output: {0}")]
    Device(String),
}

/// The output's config for the sound: 48 kHz, stereo, `f32`.
pub fn choose(
    configs: impl IntoIterator<Item = SupportedStreamConfigRange>,
) -> Option<cpal::StreamConfig> {
    configs
        .into_iter()
        .find(|c| {
            c.channels() == 2
                && c.sample_format() == SampleFormat::F32
                && c.min_sample_rate() <= RATE
                && RATE <= c.max_sample_rate()
        })
        .map(|c| c.with_sample_rate(RATE).config())
}

/// A sound playing; dropping it stops the sound.
pub struct Playing {
    stream: cpal::Stream,
    sound: Arc<Mutex<FocusSound>>,
}

/// Plays `sound` on the default output, from now.
pub fn play(sound: FocusSound) -> Result<Playing, OutputError> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or(OutputError::NoDevice)?;
    let configs = device
        .supported_output_configs()
        .map_err(|e| OutputError::Device(e.to_string()))?;
    let config = choose(configs).ok_or(OutputError::Unsupported)?;
    let sound = Arc::new(Mutex::new(sound));
    let playing = Arc::clone(&sound);
    let mut scratch = Scratch::default();
    let stream = device
        .build_output_stream(
            config,
            move |frames: &mut [f32], _| {
                let mut sound = playing.lock().unwrap_or_else(PoisonError::into_inner);
                sound.fill_interleaved(frames, &mut scratch);
            },
            |_| {},
            None,
        )
        .map_err(|e| OutputError::Device(e.to_string()))?;
    stream
        .play()
        .map_err(|e| OutputError::Device(e.to_string()))?;
    Ok(Playing { stream, sound })
}

impl Playing {
    /// Stops asking for frames: the score, and a pomodoro's time, wait.
    pub fn pause(&self) -> Result<(), OutputError> {
        self.stream
            .pause()
            .map_err(|e| OutputError::Device(e.to_string()))
    }

    /// Goes on where it was paused.
    pub fn resume(&self) -> Result<(), OutputError> {
        self.stream
            .play()
            .map_err(|e| OutputError::Device(e.to_string()))
    }

    /// Goes on from `seconds`, later in the score.
    pub fn skip_to(&self, seconds: f64) {
        self.with(|s| s.skip_to(seconds));
    }

    /// Seconds played.
    pub fn position(&self) -> f64 {
        self.with(|s| s.position())
    }

    /// When the sound ends, seconds; `None` when it never does.
    pub fn length(&self) -> Option<f64> {
        self.with(|s| s.length())
    }

    /// The score's markers, in order.
    pub fn marks(&self) -> Vec<Mark> {
        self.with(|s| s.marks())
    }

    /// The block playing now, by its marker.
    pub fn current(&self) -> Option<Mark> {
        self.with(|s| s.current())
    }

    fn with<T>(&self, f: impl FnOnce(&mut FocusSound) -> T) -> T {
        f(&mut self.sound.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[cfg(test)]
mod tests {
    use cpal::SupportedBufferSize;

    use super::*;

    fn range(
        channels: u16,
        min: u32,
        max: u32,
        format: SampleFormat,
    ) -> SupportedStreamConfigRange {
        SupportedStreamConfigRange::new(
            channels,
            min,
            max,
            SupportedBufferSize::Range { min: 64, max: 4096 },
            format,
        )
    }

    #[test]
    fn the_output_is_48_khz_stereo_f32() {
        let config = choose([
            range(1, 8_000, 96_000, SampleFormat::F32),
            range(2, 44_100, 44_100, SampleFormat::F32),
            range(2, 8_000, 96_000, SampleFormat::I16),
            range(2, 8_000, 192_000, SampleFormat::F32),
        ])
        .expect("a config");
        assert_eq!(config.channels, 2);
        assert_eq!(config.sample_rate, RATE);
    }

    #[test]
    fn an_output_without_48_khz_is_refused() {
        assert!(choose([range(2, 44_100, 44_100, SampleFormat::F32)]).is_none());
    }
}
