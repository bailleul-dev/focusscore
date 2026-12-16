//! # focusscore-ffi
//!
//! A sound to work by behind a narrow C interface, so that a host in any
//! language plays it while the rules stay in Rust: it only asks for frames,
//! skips to a marker and reads the markers.
//!
//! - **iOS, Android**: built as a static library; the declarations are in
//!   `include/focusscore.h`, with a `module.modulemap` for Swift
//!   (`import FocusScoreFFI`).
//! - **The web**: built for `wasm32-unknown-unknown`, the same functions are
//!   the module's exports; `js/` plays them in an AudioWorklet. A host
//!   without an allocator of its own takes its buffers from
//!   [`focusscore_buffer_new`].
//!
//! Every function takes the handle [`focusscore_new`] returns and is called
//! by one thread at a time; the handle is freed by [`focusscore_free`].

use std::ffi::{CString, c_char};

use focusscore::{Ambiance, FocusRequest, FocusSound, RATE};

/// A sound to work by, playing (opaque to C).
pub struct FocusScore {
    sound: FocusSound,
}

/// A new sound: `ambiance` 0 for music to work by, 1 for brown noise, 2 for
/// coherence, 3 meditation, 4 hypnosis, 5 sleep ([`Ambiance::code`]); any
/// other is 0. `pomodoro` is for 0 and 1 only. Never null.
#[unsafe(no_mangle)]
pub extern "C" fn focusscore_new(
    seed: u64,
    ambiance: u8,
    pomodoro: bool,
    beat: bool,
) -> *mut FocusScore {
    let request = FocusRequest {
        seed,
        ambiance: Ambiance::from_code(ambiance).unwrap_or(Ambiance::Music),
        pomodoro,
        beat,
    };
    Box::into_raw(Box::new(FocusScore {
        sound: FocusSound::new(request),
    }))
}

/// Frames a second of what [`focusscore_fill`] writes.
#[unsafe(no_mangle)]
pub extern "C" fn focusscore_rate() -> u32 {
    RATE
}

/// Writes the next `frames` frames into `left` and `right`.
///
/// # Safety
///
/// `sound` comes from [`focusscore_new`] and is not freed; `left` and
/// `right` each point to `frames` writable floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_fill(
    sound: *mut FocusScore,
    left: *mut f32,
    right: *mut f32,
    frames: usize,
) {
    if sound.is_null() || left.is_null() || right.is_null() || frames == 0 {
        return;
    }
    // SAFETY: the caller hands a live handle and two buffers of `frames`.
    let (sound, left, right) = unsafe {
        (
            &mut *sound,
            std::slice::from_raw_parts_mut(left, frames),
            std::slice::from_raw_parts_mut(right, frames),
        )
    };
    sound.sound.fill(left, right);
}

/// Seconds played (pauses aside: the score waits with the player).
///
/// # Safety
///
/// `sound` comes from [`focusscore_new`] and is not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_position(sound: *const FocusScore) -> f64 {
    // SAFETY: a live handle, or null.
    unsafe { sound.as_ref() }.map_or(0.0, |s| s.sound.position())
}

/// When the sound ends, seconds; a negative number when it never does.
///
/// # Safety
///
/// `sound` comes from [`focusscore_new`] and is not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_length(sound: *const FocusScore) -> f64 {
    // SAFETY: a live handle, or null.
    unsafe { sound.as_ref() }
        .and_then(|s| s.sound.length())
        .unwrap_or(-1.0)
}

/// Goes on from `seconds`, later in the score (« skip to the next block »).
///
/// # Safety
///
/// `sound` comes from [`focusscore_new`] and is not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_skip_to(sound: *mut FocusScore, seconds: f64) {
    // SAFETY: a live handle, or null.
    if let Some(sound) = unsafe { sound.as_mut() } {
        sound.sound.skip_to(seconds);
    }
}

/// The score's markers as JSON, `[{"at": seconds, "name": "work 1"}, …]`,
/// to be freed by [`focusscore_string_free`].
///
/// # Safety
///
/// `sound` comes from [`focusscore_new`] and is not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_markers(sound: *const FocusScore) -> *mut c_char {
    // SAFETY: a live handle, or null.
    let json = unsafe { sound.as_ref() }
        .and_then(|s| serde_json::to_string(&s.sound.marks()).ok())
        .unwrap_or_else(|| "[]".to_owned());
    CString::new(json).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Frees a string this library returned.
///
/// # Safety
///
/// `text` comes from this library and is freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_string_free(text: *mut c_char) {
    if !text.is_null() {
        // SAFETY: made by `CString::into_raw` here, freed once.
        drop(unsafe { CString::from_raw(text) });
    }
}

/// Frees a sound.
///
/// # Safety
///
/// `sound` comes from [`focusscore_new`] and is freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_free(sound: *mut FocusScore) {
    if !sound.is_null() {
        // SAFETY: made by `Box::into_raw` here, freed once.
        drop(unsafe { Box::from_raw(sound) });
    }
}

/// A buffer of `len` floats, zeroed, for a host without an allocator of its
/// own (WebAssembly). Null when `len` is 0.
#[unsafe(no_mangle)]
pub extern "C" fn focusscore_buffer_new(len: usize) -> *mut f32 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    Box::into_raw(vec![0.0f32; len].into_boxed_slice()).cast()
}

/// Frees a buffer from [`focusscore_buffer_new`].
///
/// # Safety
///
/// `buffer` comes from [`focusscore_buffer_new`] with this `len`, and is
/// freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn focusscore_buffer_free(buffer: *mut f32, len: usize) {
    if !buffer.is_null() && len > 0 {
        // SAFETY: made by `focusscore_buffer_new(len)`, freed once.
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(buffer, len)) });
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    #[test]
    fn a_pomodoro_plays_through_the_c_interface() {
        let sound = focusscore_new(5, 0, true, true);
        let frames = 4_800;
        let left = focusscore_buffer_new(frames);
        let right = focusscore_buffer_new(frames);
        unsafe {
            for _ in 0..30 {
                focusscore_fill(sound, left, right, frames);
            }
            assert!((focusscore_position(sound) - 3.0).abs() < 1e-9);
            assert_eq!(focusscore_length(sound), 130.0 * 60.0 + 8.0);
            let text = focusscore_markers(sound);
            let json = CStr::from_ptr(text).to_string_lossy().into_owned();
            focusscore_string_free(text);
            let markers: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
            assert_eq!(markers.len(), 9);
            assert_eq!(markers[1]["name"], "pause 1");
            assert_eq!(markers[1]["at"], 1500.0);
            focusscore_skip_to(sound, 1500.0);
            assert_eq!(focusscore_position(sound), 1500.0);
            focusscore_fill(sound, left, right, frames);
            let heard = std::slice::from_raw_parts(left, frames)
                .iter()
                .any(|s| *s != 0.0);
            assert!(heard);
            focusscore_buffer_free(left, frames);
            focusscore_buffer_free(right, frames);
            focusscore_free(sound);
        }
    }

    #[test]
    fn an_endless_sound_has_no_length_and_no_markers() {
        let sound = focusscore_new(5, 1, false, false);
        unsafe {
            assert!(focusscore_length(sound) < 0.0);
            let text = focusscore_markers(sound);
            assert_eq!(CStr::from_ptr(text).to_str().unwrap(), "[]");
            focusscore_string_free(text);
            focusscore_free(sound);
        }
    }

    #[test]
    fn null_handles_and_empty_buffers_do_nothing() {
        unsafe {
            focusscore_fill(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                8,
            );
            assert_eq!(focusscore_position(std::ptr::null()), 0.0);
            assert!(focusscore_length(std::ptr::null()) < 0.0);
            focusscore_skip_to(std::ptr::null_mut(), 10.0);
            focusscore_free(std::ptr::null_mut());
            focusscore_string_free(std::ptr::null_mut());
        }
        assert!(focusscore_buffer_new(0).is_null());
        assert_eq!(focusscore_rate(), 48_000);
    }
}
