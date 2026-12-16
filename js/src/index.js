// Plays focusscore in the browser: compiles the WebAssembly module, loads the
// worklet and connects it. Pausing is the context's: `suspend()` stops asking
// for frames, so the score, and a pomodoro's time, wait with the listener.

/** The rate the score is played at; the browser resamples to the device. */
export const RATE = 48000;

/**
 * @param {object} options
 * @param {{seed: number|bigint, ambiance: 'music'|'brown'|'coherence'|'meditation'|'hypnosis'|'sleep', pomodoro: boolean, beat: boolean}} options.request
 * @param {string|URL} options.wasm URL of focusscore_ffi.wasm
 * @param {string|URL} [options.processor] URL of processor.js (default: next to this file)
 * @param {AudioContext} [options.context] at 48 kHz; one is made if absent
 * @param {AudioNode} [options.destination] default: the context's destination
 * @param {(state: {position: number, length: number|null, current: {at: number, name: string}|null}) => void} [options.onPosition]
 */
export async function playFocusScore(options) {
  const context = options.context ?? new AudioContext({ sampleRate: RATE });
  if (context.sampleRate !== RATE) {
    throw new Error(`focusscore plays at ${RATE} Hz; this AudioContext runs at ${context.sampleRate} Hz`);
  }
  const processor = options.processor ?? new URL('./processor.js', import.meta.url);
  const [module] = await Promise.all([
    WebAssembly.compileStreaming(fetch(options.wasm)),
    context.audioWorklet.addModule(processor),
  ]);
  const node = new AudioWorkletNode(context, 'focusscore', {
    numberOfInputs: 0,
    outputChannelCount: [2],
    processorOptions: { module, request: options.request },
  });
  node.connect(options.destination ?? context.destination);
  const waiting = [];
  node.port.onmessage = ({ data }) => {
    if (data.type === 'position') options.onPosition?.(data);
    else if (data.type === 'marks') waiting.shift()?.(data.marks);
  };
  return {
    context,
    node,
    /** Goes on from `seconds`, later in the score. */
    skipTo(seconds) {
      node.port.postMessage({ type: 'skip', seconds });
    },
    /** The score's markers: [{at, name}]. */
    marks() {
      return new Promise((resolve) => {
        waiting.push(resolve);
        node.port.postMessage({ type: 'marks' });
      });
    },
    pause: () => context.suspend(),
    resume: () => context.resume(),
    /** Stops for good. */
    stop() {
      node.disconnect();
      node.port.close();
    },
  };
}
