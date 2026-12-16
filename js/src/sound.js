// A sound to work by over focusscore's WebAssembly module: the same
// functions as the C interface (crates/ffi). Pure JavaScript with no DOM,
// so that it runs in an AudioWorkletGlobalScope, a worker or Node alike.

/** Frames the module is asked for at most at a time. */
const BLOCK = 1024;

/** The ambiances, in the order of their codes (Rust's Ambiance::code). */
const AMBIANCES = ['music', 'brown', 'coherence', 'meditation', 'hypnosis', 'sleep'];

export class FocusScoreSound {
  /**
   * @param {WebAssembly.Module} module focusscore_ffi.wasm, compiled
   * @param {{seed: number|bigint, ambiance: 'music'|'brown'|'coherence'|'meditation'|'hypnosis'|'sleep', pomodoro: boolean, beat: boolean}} request
   */
  constructor(module, request) {
    this.exports = new WebAssembly.Instance(module, {}).exports;
    const e = this.exports;
    this.rate = e.focusscore_rate();
    this.handle = e.focusscore_new(
      BigInt(request.seed),
      Math.max(0, AMBIANCES.indexOf(request.ambiance)),
      request.pomodoro ? 1 : 0,
      request.beat ? 1 : 0,
    );
    this.left = e.focusscore_buffer_new(BLOCK);
    this.right = e.focusscore_buffer_new(BLOCK);
  }

  /** Writes the next frames into two Float32Arrays of the same length. */
  fill(left, right) {
    const e = this.exports;
    const frames = Math.min(left.length, right.length);
    for (let at = 0; at < frames; at += BLOCK) {
      const n = Math.min(BLOCK, frames - at);
      e.focusscore_fill(this.handle, this.left, this.right, n);
      // The memory may have grown: its views are taken after each call.
      const memory = e.memory.buffer;
      left.set(new Float32Array(memory, this.left, n), at);
      right.set(new Float32Array(memory, this.right, n), at);
    }
  }

  /** Seconds played. */
  get position() {
    return this.exports.focusscore_position(this.handle);
  }

  /** When the sound ends, seconds; null when it never does. */
  get length() {
    const length = this.exports.focusscore_length(this.handle);
    return length < 0 ? null : length;
  }

  /** Goes on from `seconds`, later in the score. */
  skipTo(seconds) {
    this.exports.focusscore_skip_to(this.handle, seconds);
  }

  /** The score's markers: [{at, name}], none for an endless sound. */
  marks() {
    const e = this.exports;
    const text = e.focusscore_markers(this.handle);
    if (text === 0) return [];
    const bytes = new Uint8Array(e.memory.buffer, text);
    const json = new TextDecoderLite().decode(bytes.subarray(0, bytes.indexOf(0)));
    e.focusscore_string_free(text);
    return JSON.parse(json);
  }

  /** The block playing now, by its marker; null when there is none. */
  current() {
    const now = this.position;
    return this.marks().findLast((m) => m.at <= now) ?? null;
  }

  /** Frees the sound; it cannot be used after. */
  free() {
    const e = this.exports;
    e.focusscore_buffer_free(this.left, BLOCK);
    e.focusscore_buffer_free(this.right, BLOCK);
    e.focusscore_free(this.handle);
    this.handle = 0;
  }
}

// AudioWorkletGlobalScope has no TextDecoder; the markers are ASCII JSON.
class TextDecoderLite {
  decode(bytes) {
    let text = '';
    for (const b of bytes) text += String.fromCharCode(b);
    return text;
  }
}
