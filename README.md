# focusscore

A sound to work by, composed and played on the spot. You can ask for:
- **music to work by, or brown noise**;
- **music for cardiac coherence** (it guides the breath: in 4 s, out 6 s), **for meditation, for hypnosis or to fall asleep**: it settles over five minutes, then stays;
- **endless, or as a pomodoro** when it is to work by: four rounds of 25 minutes, with pauses and soft bells;
- **a binaural beat**, for headphones.

The composer writes the score as MIDI 2.0 events, one phrase at a time, and never stops by itself. Its harmony:
- comes from a beam search on Chew's spiral array, Lerdahl's chord distance and Plomp–Levelt roughness;
- uses gentle modes, with no pulling cadence;
- moves in phrases that leave home, go further and come back.

A performer then turns the score into 48 kHz stereo. Everything is pure Rust and deterministic. The same request always gives the same samples, whatever the sizes of the blocks the audio device asks for.

The same Rust plays everywhere:
- in a native app or a game engine, through `cpal`;
- on iOS and Android, as a C library;
- in the browser, as a WebAssembly module in an AudioWorklet.

## Use

```toml
[dependencies]
focusscore = { git = "https://github.com/bailleul-dev/focusscore", tag = "v0.1.0" }
focusscore-cpal = { git = "https://github.com/bailleul-dev/focusscore", tag = "v0.1.0" }
```

```rust
use focusscore::{Ambiance, FocusRequest, FocusSound};

let sound = FocusSound::new(FocusRequest {
    seed: 7,
    ambiance: Ambiance::Music,
    pomodoro: true,
    beat: false,
});
let playing = focusscore_cpal::play(sound)?;
// playing.pause(), resume(), skip_to(seconds), position(), current(), marks()
```

Without `focusscore-cpal`, call `FocusSound::fill(left, right)` from any audio callback.

### Pomodoro blocks

A pomodoro's blocks are markers in the score. Their names are stable: `work 1`…`work 4`, `pause 1`…`pause 3`, `long pause`, `end`.
- `marks()` lists the markers and `current()` gives the block playing now.
- `skip_to(mark.at)` jumps to a block (« skip to the next block »).
- Pausing is just not asking for frames: the score, and the pomodoro's time, wait with the listener.

## Crates

| Crate | What it is |
|---|---|
| `focusscore` | The entry point: `FocusSound`, the composer and the reference performer behind one type. |
| `focusscore-core` | The pure domain. It holds:<ul><li>the composer (`domain::composer`) and its harmony, pitch and score;</li><li>the guided session's arc and its whole-file synthesiser and mix (voice over music, −20 LUFS, −1 dBTP);</li><li>the **`Performer` port** and the `Player` that drives one.</li></ul> |
| `focusscore-performer` | The reference `Performer`, `Synth`:<ul><li>additive pads, glints and a drone through a filter and a reverb;</li><li>brown noise, a bell and exact binaural sines;</li><li>a fixed gain and a soft limiter.</li></ul> |
| `focusscore-ffi` | The C interface (`include/focusscore.h`, `import FocusScoreFFI` in Swift). It is a static library for iOS and Android, and the WebAssembly module for the browser. |
| `focusscore-cpal` | The reference output: the system's default device through `cpal` (macOS, Linux, Windows, Android). |
| `focusscore-testkit` | The `Performer` conformance suite. |
| `js/` | The browser side: `playFocusScore()`, the AudioWorklet processor and `FocusScoreSound`, all over the WebAssembly module. |

### Your own performer

How the score sounds is the performer's business; when it sounds is the score's. To play the events another way (your own synthesiser, MIDI out to an instrument, a sampler), implement `Performer` and drive it with `Player::new(composer, performer)`. Then run the conformance suite on it. It checks that:
- blocks of any size give the same frames;
- there is no click between blocks;
- a jump lands where it was asked.

```rust
// tests/conformance.rs
focusscore_testkit::performer_conformance_tests!(MyPerformer::new);
```

### Your own output

An output only asks `FocusSound::fill` for frames from its audio callback. `focusscore-cpal` is about a hundred lines to copy from.

## In the browser

Build the module with `make wasm`, which writes `js/dist/focusscore.wasm`. Serve it with `js/src/`, then:

```js
import { playFocusScore } from 'focusscore';

const playing = await playFocusScore({
  wasm: '/focusscore.wasm',
  request: { seed: 7, ambiance: 'music', pomodoro: true, beat: false },
  onPosition: ({ position, current }) => console.log(position, current?.name),
});
// playing.pause(), resume(), skipTo(seconds), marks(), stop()
```

How it plays:
- The module has no imports.
- The worklet instantiates it itself and asks it for 128 frames at a time.
- The `AudioContext` runs at 48 kHz, and the browser resamples to the device.
- `playFocusScore` must be called from a user gesture, like any audio in a page.

## What the sound aims at

[docs/targets.md](docs/targets.md) has the invariants (`F1`–`F9`, each tested by name) and the targets from the research (`C1`–`C28`, with their sources) that the comments cite.

## Develop

```sh
make check   # fmt, clippy, every Rust test, the wasm build and the JS tests
```

You need the toolchain in `rust-toolchain.toml` (with `wasm32-unknown-unknown`), Node ≥ 22, and, on Linux, ALSA's headers (`libasound2-dev`).

## Licence

MIT.
