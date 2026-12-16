//! The sound domain: pitch, the session's arc, the score and stereo audio;
//! the composer that writes a score, the synthesiser that plays it and the
//! mix that lays the voice over it.

pub mod arc;
pub mod compose;
pub mod composer;
pub mod dsp;
pub mod focus;
pub mod harmony;
pub mod loudness;
pub mod midi;
pub mod mix;
pub mod pcm;
pub mod phrase;
pub mod pitch;
pub mod random;
pub mod resample;
pub mod score;
pub mod synth;
