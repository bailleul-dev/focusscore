//! # focusscore-core
//!
//! The background sound of a guided session. A session's [`Arc`]
//! (its phases and the tension each one aims at) and the voice's timeline go
//! into a composer that writes a [`Score`]: data that validates and can be
//! drawn without being played. A synthesiser then plays the score, and the mix
//! lays the voice over it. Everything here is pure and deterministic: a seed
//! and a request always give the same samples.
//!
//! - [`compose`] writes the score: key, progression (beam search on Chew's
//!   spiral array, Lerdahl's chord distance and Plomp–Levelt roughness),
//!   voicing, drone, beat;
//! - [`render`] plays it as 48 kHz stereo;
//! - [`mix`] brings the 24 kHz voice in, ducks the music under it, and
//!   masters to −20 LUFS and −1 dBTP.
//!
//! [`Arc`]: domain::arc::Arc
//! [`Score`]: domain::score::Score
//! [`compose`]: domain::compose::compose
//! [`render`]: domain::synth::render
//! [`mix`]: domain::mix::mix

pub mod application;
pub mod domain;
