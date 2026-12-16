// focusscore: a sound to work by, composed and played on the device.
// The C side of crates/ffi: see its src/lib.rs for each function. Every
// function takes the handle focusscore_new returns, from one thread at a time.
#ifndef FOCUSSCORE_H
#define FOCUSSCORE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct FocusScore FocusScore;

/// A new sound: ambiance 0 for music to work by, 1 brown noise, 2 coherence,
/// 3 meditation, 4 hypnosis, 5 sleep. pomodoro is for 0 and 1 only. Never null.
FocusScore *focusscore_new(uint64_t seed, uint8_t ambiance, bool pomodoro, bool beat);
/// Frames a second of what focusscore_fill writes (48000).
uint32_t focusscore_rate(void);
/// Writes the next frames into left and right (frames floats each).
void focusscore_fill(FocusScore *sound, float *left, float *right, size_t frames);
/// Seconds played.
double focusscore_position(const FocusScore *sound);
/// When the sound ends, seconds; negative when it never does.
double focusscore_length(const FocusScore *sound);
/// Goes on from seconds, later in the score.
void focusscore_skip_to(FocusScore *sound, double seconds);
/// The markers as JSON [{"at": s, "name": "work 1"}, …]; free with focusscore_string_free.
char *focusscore_markers(const FocusScore *sound);
/// Frees a string this library returned.
void focusscore_string_free(char *text);
/// Frees a sound.
void focusscore_free(FocusScore *sound);
/// A buffer of len floats, zeroed, for hosts without an allocator of their own (WebAssembly).
float *focusscore_buffer_new(size_t len);
/// Frees a buffer from focusscore_buffer_new, given its length.
void focusscore_buffer_free(float *buffer, size_t len);

#endif
